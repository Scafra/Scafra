//! Runs each job when its time comes.

use std::{
    convert::Infallible,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, PoisonError, Weak,
    },
    time::{Duration, Instant, SystemTime},
};

use scafra_core::{AsyncResource, HookFuture};
use scafra_foundation::{
    clock::{millis, Clock},
    current,
    metrics::{Counter, Histogram},
    AppRuntime, ShutdownPolicy, ShutdownReason,
};
use tokio::{sync::watch, task::JoinSet};
use tracing::Instrument;

use crate::{Claim, JobLock, Schedule};

/// What happens when a run is due and the last one is not done.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Overlap {
    /// The new run is dropped.
    #[default]
    Skip,
    /// One run waits. More than one become a single run.
    Queue,
    /// They run at the same time.
    Parallel,
}

/// What happens with runs that nobody could start in time, because the computer
/// slept or, for a job with a lock, no instance was running.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Missed {
    /// One run makes up for all of them.
    #[default]
    Once,
    /// They are dropped.
    Skip,
    /// Each one runs, the oldest first.
    All,
}

/// A run that starts later than this was missed.
const LATE: Duration = Duration::from_secs(60);

/// More missed runs than this are dropped, the oldest first.
const MOST_MISSED: usize = 1_000;

/// An instance that disappears holds a lock this long.
const LEASE: Duration = Duration::from_secs(30);

/// How a job runs.
#[derive(Debug, Clone)]
pub struct JobSpec {
    /// The name in the configuration and the metrics.
    pub name: String,
    /// When it runs.
    pub schedule: Schedule,
    /// What happens when it still runs at the next time.
    pub overlap: Overlap,
    /// What happens when its time passed while nothing ran.
    pub missed: Missed,
}

type Work = Arc<dyn Fn() -> HookFuture + Send + Sync>;

/// One job. The work is made again for each run.
#[derive(Clone)]
pub struct Job {
    spec: JobSpec,
    lock: Option<Arc<dyn JobLock>>,
    work: Work,
}

impl Job {
    /// A job that does this work.
    pub fn new(spec: JobSpec, work: impl Fn() -> HookFuture + Send + Sync + 'static) -> Self {
        Self {
            spec,
            lock: None,
            work: Arc::new(work),
        }
    }

    /// One instance of the application runs it.
    pub fn with_lock(mut self, lock: Arc<dyn JobLock>) -> Self {
        self.lock = Some(lock);
        self
    }
}

/// What a job has done and does next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobReport {
    /// The name in the configuration and the metrics.
    pub name: String,
    /// When it runs, for people.
    pub schedule: String,
    /// One instance at a time runs it.
    pub locked: bool,
    /// How many runs are going on.
    pub running: usize,
    /// When it runs next.
    pub next: Option<SystemTime>,
    /// When it began the last time.
    pub last_started: Option<SystemTime>,
    /// How long the last run took.
    pub last_duration: Option<Duration>,
    /// Of the last run that failed.
    pub last_error: Option<String>,
    /// How often it has run.
    pub runs: u64,
    /// How often it failed.
    pub failures: u64,
    /// Dropped because the last run was not done, or was too late.
    pub skipped: u64,
}

/// Why a job was not run by hand.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum RunError {
    /// There is no job with this name.
    #[error("there is no job named `{0}`")]
    Unknown(String),
    /// It runs already.
    #[error("the job `{0}` runs already")]
    Running(String),
    /// It ran, and failed.
    #[error("the job `{0}` failed: {1}")]
    Failed(String, String),
}

struct Entry {
    job: Job,
    report: Mutex<JobReport>,
    /// The loop has nothing to do before this time. `None` while it works.
    waiting: Mutex<Option<SystemTime>>,
}

impl Entry {
    fn update(&self, change: impl FnOnce(&mut JobReport)) {
        change(&mut lock(&self.report));
    }
}

struct Inner {
    clock: Clock,
    entries: Mutex<Vec<Arc<Entry>>>,
    running: Mutex<JoinSet<()>>,
    stopping: watch::Sender<bool>,
    /// Changes whenever a job starts, ends or begins to wait.
    changed: watch::Sender<u64>,
    /// Tells this instance from the others.
    instance: String,
    runs: Counter,
    duration: Histogram,
    /// The application holds the jobs, so they must not hold it.
    application: Weak<AppRuntime>,
}

/// The scheduled jobs of the application. Inject it as `Jobs`.
#[derive(Clone)]
pub struct Jobs(Arc<Inner>);

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Jobs {
    /// Jobs that follow this clock.
    pub fn new(clock: Clock, application: &Arc<AppRuntime>) -> Self {
        let metrics = application.metrics();
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let instance = format!(
            "{}-{}-{}",
            std::process::id(),
            millis(SystemTime::now()),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        Self(Arc::new(Inner {
            clock,
            entries: Mutex::default(),
            running: Mutex::new(JoinSet::new()),
            stopping: watch::Sender::new(false),
            changed: watch::Sender::new(0),
            instance,
            runs: metrics.counter("scafra.job.runs", "Runs of scheduled jobs."),
            duration: metrics.histogram("scafra.job.duration", "Time that a job takes."),
            application: Arc::downgrade(application),
        }))
    }

    /// Adds a job. It is not started before [`Jobs::start`].
    pub fn add(&self, job: Job) {
        let report = JobReport {
            name: job.spec.name.clone(),
            schedule: job.spec.schedule.to_string(),
            locked: job.lock.is_some(),
            running: 0,
            next: None,
            last_started: None,
            last_duration: None,
            last_error: None,
            runs: 0,
            failures: 0,
            skipped: 0,
        };
        lock(&self.0.entries).push(Arc::new(Entry {
            job,
            report: Mutex::new(report),
            waiting: Mutex::new(None),
        }));
    }

    /// Follows the schedules from now on.
    pub fn start(&self) {
        let entries = lock(&self.0.entries).clone();
        for entry in entries {
            let jobs = self.clone();
            self.spawn(async move { jobs.follow(entry).await });
        }
    }

    /// Every job, in the order they were added.
    pub fn report(&self) -> Vec<JobReport> {
        lock(&self.0.entries)
            .iter()
            .map(|entry| lock(&entry.report).clone())
            .collect()
    }

    /// Runs a job now, also when it is not its time, and waits for it.
    pub async fn run(&self, name: &str) -> Result<(), RunError> {
        let entry = lock(&self.0.entries)
            .iter()
            .find(|entry| entry.job.spec.name == name)
            .cloned()
            .ok_or_else(|| RunError::Unknown(name.to_owned()))?;
        if entry.job.spec.overlap != Overlap::Parallel && lock(&entry.report).running > 0 {
            return Err(RunError::Running(name.to_owned()));
        }
        let now = millis(self.0.clock.now());
        match self.claimed(&entry, now).await {
            Some(outcome) => outcome.map_err(|error| RunError::Failed(name.to_owned(), error)),
            None => Err(RunError::Running(name.to_owned())),
        }
    }

    /// Waits until everything that is due has run. For tests that have moved
    /// the clock.
    pub async fn settled(&self) {
        let mut changed = self.0.changed.subscribe();
        loop {
            changed.mark_unchanged();
            let now = self.0.clock.now();
            let settled = lock(&self.0.entries).iter().all(|entry| {
                lock(&entry.report).running == 0
                    && lock(&entry.waiting).is_some_and(|until| until > now)
            });
            // The sender lives as long as `self`.
            if settled || changed.changed().await.is_err() {
                return;
            }
        }
    }

    fn spawn(&self, work: impl std::future::Future<Output = ()> + Send + 'static) {
        let mut running = lock(&self.0.running);
        if *self.0.stopping.borrow() {
            return;
        }
        while running.try_join_next().is_some() {}
        running.spawn(work);
    }

    fn changed(&self) {
        self.0
            .changed
            .send_modify(|version| *version = version.wrapping_add(1));
    }

    /// The loop of one job.
    async fn follow(self, entry: Arc<Entry>) {
        let spec = &entry.job.spec;
        let mut stopping = self.0.stopping.subscribe();
        let mut last = self.first(&entry).await;
        loop {
            let Some(next) = spec.schedule.next(last) else {
                entry.update(|report| report.next = None);
                *lock(&entry.waiting) = Some(SystemTime::UNIX_EPOCH + Duration::from_secs(1 << 40));
                self.changed();
                return;
            };
            entry.update(|report| report.next = Some(next));
            *lock(&entry.waiting) = Some(next);
            self.changed();
            tokio::select! {
                () = self.0.clock.sleep_until(next) => {}
                _ = stopping.wait_for(|stopping| *stopping) => return,
            }
            *lock(&entry.waiting) = None;
            let now = self.0.clock.now();
            last = self.catch_up(&entry, last, now).await;
            if *stopping.borrow() {
                return;
            }
        }
    }

    /// Runs what is due, and answers with the time to plan from.
    async fn catch_up(&self, entry: &Arc<Entry>, last: SystemTime, now: SystemTime) -> SystemTime {
        let spec = &entry.job.spec;
        if matches!(spec.schedule, Schedule::After(_)) {
            self.claimed(entry, millis(now)).await;
            return self.0.clock.now();
        }
        let due = slots(&spec.schedule, last, now);
        // The rhythm is kept, also when this instance woke up late.
        let Some(newest) = due.last().copied() else {
            return now;
        };
        let on_time = |slot: &SystemTime| now.duration_since(*slot).unwrap_or_default() <= LATE;
        let runs = match spec.missed {
            Missed::Once => due.last().into_iter().copied().collect(),
            Missed::Skip => due
                .last()
                .filter(|slot| on_time(slot))
                .into_iter()
                .copied()
                .collect(),
            Missed::All => due.clone(),
        };
        let dropped = due.len() - runs.len();
        if dropped > 0 {
            tracing::info!(job = %spec.name, runs = dropped, "scheduled runs were missed");
            entry.update(|report| report.skipped += dropped as u64);
        }
        for slot in runs {
            if spec.overlap == Overlap::Parallel {
                let jobs = self.clone();
                let entry = Arc::clone(entry);
                // Counted here, so `settled` sees it before it starts.
                entry.update(|report| report.running += 1);
                self.spawn(async move {
                    entry.update(|report| report.running -= 1);
                    jobs.claimed(&entry, millis(slot)).await;
                });
            } else {
                self.claimed(entry, millis(slot)).await;
            }
        }
        if spec.overlap == Overlap::Parallel {
            return newest;
        }
        // What became due during the run.
        let mut from = newest;
        loop {
            let done = self.0.clock.now();
            let during = slots(&spec.schedule, from, done);
            let Some(latest) = during.last() else {
                return from;
            };
            let queued = usize::from(spec.overlap == Overlap::Queue);
            let dropped = during.len() - queued;
            if dropped > 0 {
                tracing::warn!(
                    job = %spec.name,
                    runs = dropped,
                    "scheduled runs were dropped, because the last one was not done"
                );
                entry.update(|report| report.skipped += dropped as u64);
            }
            from = *latest;
            if queued == 1 {
                self.claimed(entry, millis(*latest)).await;
            }
        }
    }

    /// The time that the first run is planned from.
    async fn first(&self, entry: &Entry) -> SystemTime {
        let now = self.0.clock.now();
        let spec = &entry.job.spec;
        let Some(store) = &entry.job.lock else {
            return now;
        };
        // Instances plan the same times when the rhythm does not depend on
        // when they were started.
        let aligned = |time: SystemTime| match spec.schedule {
            Schedule::Every(interval) => {
                let interval = i64::try_from(interval.as_millis()).unwrap_or(i64::MAX);
                scafra_foundation::clock::from_millis(
                    millis(time).div_euclid(interval).saturating_mul(interval),
                )
            }
            _ => time,
        };
        match store.not_before(&spec.name).await {
            Ok(Some(time)) => {
                let last = scafra_foundation::clock::from_millis(time.saturating_sub(1));
                match spec.schedule {
                    // `not_before` is when it is due.
                    Schedule::After(delay) => last - delay,
                    _ => aligned(last).min(now),
                }
            }
            Ok(None) => aligned(now),
            Err(error) => {
                tracing::error!(job = %spec.name, %error, "the lock of a job could not be read");
                aligned(now)
            }
        }
    }

    /// Runs the job when no other instance does. `None` means that it did not
    /// run here.
    async fn claimed(&self, entry: &Entry, slot: i64) -> Option<Result<(), String>> {
        let name = &entry.job.spec.name;
        let Some(store) = &entry.job.lock else {
            return Some(self.execute(entry).await);
        };
        let claim = || Claim {
            job: name,
            slot,
            now: millis(self.0.clock.now()),
            lease: LEASE,
            instance: &self.0.instance,
        };
        match store.claim(claim()).await {
            Ok(true) => {}
            Ok(false) => {
                tracing::debug!(job = %name, "another instance runs the job");
                return None;
            }
            Err(error) => {
                tracing::error!(job = %name, %error, "the lock of a job could not be taken");
                return None;
            }
        }
        let outcome = {
            let work = self.execute(entry);
            tokio::pin!(work);
            loop {
                tokio::select! {
                    outcome = &mut work => break outcome,
                    () = tokio::time::sleep(LEASE / 3) => {
                        if let Err(error) = store.extend(claim()).await {
                            tracing::warn!(job = %name, %error, "the lock of a job could not be extended");
                        }
                    }
                }
            }
        };
        let not_before = match entry.job.spec.schedule {
            Schedule::After(delay) => millis(self.0.clock.now() + delay),
            _ => slot.saturating_add(1),
        };
        if let Err(error) = store.release(name, &self.0.instance, not_before).await {
            tracing::error!(job = %name, %error, "the lock of a job could not be released");
        }
        Some(outcome)
    }

    async fn execute(&self, entry: &Entry) -> Result<(), String> {
        let name = &entry.job.spec.name;
        let started_at = self.0.clock.now();
        entry.update(|report| {
            report.running += 1;
            report.runs += 1;
            report.last_started = Some(started_at);
        });
        self.changed();
        let started = Instant::now();
        let span = tracing::info_span!("job", job.name = %name);
        let trace = tracing::trace_span!(
            target: "scafra::trace",
            "job",
            otel.name = %format_args!("job {name}"),
            otel.kind = "internal",
            otel.status_code = tracing::field::Empty,
            scafra.job.name = %name,
            error.type = tracing::field::Empty,
        );
        let work = (entry.job.work)();
        let application = self.0.application.upgrade();
        let work = async move {
            match application {
                Some(application) => current::within(application, work).await,
                None => work.await,
            }
        };
        let mut task = AbortOnDrop(tokio::spawn(
            async move { work.await.map_err(|error| error.to_string()) }
                .instrument(span.clone())
                .instrument(trace.clone()),
        ));
        let outcome = match (&mut task.0).await {
            Ok(outcome) => outcome,
            Err(error) => Err(panic_text(error)),
        };
        let elapsed = started.elapsed();
        entry.update(|report| {
            report.running -= 1;
            report.last_duration = Some(elapsed);
            if let Err(error) = &outcome {
                report.failures += 1;
                report.last_error = Some(error.clone());
            }
        });
        let label = if outcome.is_ok() { "ok" } else { "error" };
        if outcome.is_err() {
            trace.record("otel.status_code", "error");
            trace.record("error.type", "job_failed");
        }
        self.0
            .runs
            .add(1, &[("scafra.job.name", name), ("outcome", label)]);
        self.0
            .duration
            .record(elapsed, &[("scafra.job.name", name)]);
        span.in_scope(|| match &outcome {
            Ok(()) => tracing::debug!(job = %name, ?elapsed, "job done"),
            Err(error) => tracing::error!(job = %name, %error, ?elapsed, "job failed"),
        });
        self.changed();
        outcome
    }
}

/// The planned times after `last`, up to and including `now`.
fn slots(schedule: &Schedule, last: SystemTime, now: SystemTime) -> Vec<SystemTime> {
    if let Schedule::Every(interval) = schedule {
        // A long pause can hold very many of them.
        let passed = now.duration_since(last).unwrap_or_default().as_nanos() / interval.as_nanos();
        let passed = u32::try_from(passed).unwrap_or(u32::MAX);
        let first = passed.saturating_sub(MOST_MISSED as u32);
        return (first..passed)
            .map(|index| last + interval.saturating_mul(index + 1))
            .collect();
    }
    let mut slots = std::collections::VecDeque::new();
    let mut last = last;
    while let Some(next) = schedule.next(last).filter(|next| *next <= now) {
        if slots.len() == MOST_MISSED {
            slots.pop_front();
        }
        slots.push_back(next);
        last = next;
    }
    slots.into()
}

pub(crate) fn panic_text(error: tokio::task::JoinError) -> String {
    match error.try_into_panic() {
        Ok(panic) => {
            let text = panic
                .downcast_ref::<&str>()
                .map(|text| (*text).to_owned())
                .or_else(|| panic.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "no message".to_owned());
            format!("panicked: {text}")
        }
        Err(_) => "was cancelled".to_owned(),
    }
}

struct AbortOnDrop<T>(tokio::task::JoinHandle<T>);

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl AsyncResource for Jobs {
    type ShutdownError = Infallible;

    fn request_shutdown(&self, _reason: ShutdownReason) {
        let _running = lock(&self.0.running);
        self.0.stopping.send_replace(true);
    }

    /// Runs that have begun may finish within the grace period.
    async fn shutdown(
        &self,
        reason: ShutdownReason,
        policy: ShutdownPolicy,
    ) -> Result<(), Infallible> {
        self.request_shutdown(reason);
        let mut running = std::mem::take(&mut *lock(&self.0.running));
        let finished = async { while running.join_next().await.is_some() {} };
        if tokio::time::timeout(policy.grace_period(), finished)
            .await
            .is_err()
        {
            let names = self
                .report()
                .into_iter()
                .filter(|job| job.running > 0)
                .map(|job| job.name)
                .collect::<Vec<_>>();
            tracing::warn!(jobs = ?names, "jobs did not finish in time");
            running.shutdown().await;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
