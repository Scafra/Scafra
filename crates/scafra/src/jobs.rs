//! Jobs that run by the clock.
//!
//! ```ignore
//! #[scheduled(cron = "0 3 * * *", timezone = "Europe/Copenhagen", lock)]
//! async fn clean_up(orders: Arc<dyn Orders>) -> Result<(), DataError> {
//!     orders.delete_abandoned().await
//! }
//!
//! #[scheduled(every = "30s")]
//! async fn refresh(rates: Arc<Rates>) -> Result<(), RatesError> { ... }
//!
//! #[scheduled(delay = "1m", when = "import.enabled")]
//! async fn import(files: Arc<Files>) -> Result<(), FileError> { ... }
//! ```
//!
//! `every` counts from start to start and `delay` from end to start. The first
//! run is one interval after the application is ready.
//!
//! | Option | Meaning |
//! |---|---|
//! | `lock` | one instance of the application runs it, agreed on in the database |
//! | `overlap = skip` | drop a run while the last one works; or `queue`, `parallel` |
//! | `missed = once` | one run makes up for those nobody could start; or `skip`, `all` |
//! | `name = "..."` | the name in logs and settings; otherwise that of the function |
//!
//! An error or a panic is logged and counted, and the job runs again at its next
//! time. A run that has begun when the application stops may finish within
//! `shutdown.grace_period_seconds`.
//!
//! A schedule can be changed without a new build:
//!
//! ```yaml
//! jobs:
//!   timezone: Europe/Copenhagen # for cron without a time zone
//!   tasks:
//!     clean_up:
//!       cron: "30 4 * * *"
//!     refresh:
//!       enabled: false
//! ```

use std::{
    collections::BTreeMap,
    ops::Deref,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use scafra_core::{AsyncResource, BoxError, HookFuture};
use scafra_foundation::{ShutdownPolicy, ShutdownReason};
pub use scafra_jobs::*;

#[cfg(feature = "data")]
pub use crate::queue::JobQueue;
use serde::{Deserialize, Serialize};

use crate::{__private::GraphContext, Clock, Config};

/// The section `jobs` of the configuration.
#[derive(Debug, Clone, Serialize, Deserialize, Config)]
#[config(prefix = "jobs")]
#[serde(default, deny_unknown_fields)]
pub struct JobsSettings {
    /// `false` keeps every job from starting by itself.
    pub enabled: bool,
    /// For cron expressions without a time zone, such as `Europe/Copenhagen`.
    pub timezone: String,
    /// Functions with `#[job]`.
    pub queue: QueueSettings,
    /// Changes to single jobs, by name.
    pub tasks: BTreeMap<String, JobSettings>,
}

impl Default for JobsSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            timezone: "UTC".to_owned(),
            queue: QueueSettings::default(),
            tasks: BTreeMap::new(),
        }
    }
}

/// How the jobs of the queue run.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct QueueSettings {
    /// `false` leaves the work to other instances. Jobs can still be added.
    pub enabled: bool,
    /// Jobs that this instance runs at a time.
    pub concurrency: usize,
    /// How often a job that failed runs again.
    pub retries: u32,
    /// Before the first of them. It doubles, up to one hour.
    pub retry_delay_ms: u64,
    /// How often the table is read for jobs that other instances added.
    pub poll_ms: u64,
}

impl Default for QueueSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            concurrency: 10,
            retries: 4,
            retry_delay_ms: 5_000,
            poll_ms: 1_000,
        }
    }
}

/// What the configuration changes for one job.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct JobSettings {
    /// Whether it runs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// When it runs, in place of what the code says.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cron: Option<String>,
    /// The time zone of `cron`, such as `Europe/Copenhagen`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timezone: Option<String>,
    /// Such as `30s`, `5m` or `1h`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub every: Option<String>,
    /// How long to wait after it ended.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delay: Option<String>,
}

/// The scheduled jobs of the application. Inject it to see how they are doing,
/// or to run one at once.
#[derive(Clone)]
pub struct Jobs(Arc<Scheduled>);

struct Scheduled {
    jobs: scafra_jobs::Jobs,
    settings: JobsSettings,
    names: Mutex<Vec<String>>,
    problems: Mutex<Vec<String>>,
}

impl Deref for Jobs {
    type Target = scafra_jobs::Jobs;

    fn deref(&self) -> &Self::Target {
        &self.0.jobs
    }
}

/// When a function with `#[scheduled]` runs, as it is written.
#[doc(hidden)]
#[derive(Debug, Clone, Copy)]
pub enum Written {
    Cron(&'static str, Option<&'static str>),
    Every(u64),
    After(u64),
}

/// Used by generated code.
#[doc(hidden)]
pub struct Function {
    pub name: &'static str,
    pub schedule: Written,
    pub overlap: Overlap,
    pub missed: Missed,
    pub lock: Option<Arc<dyn JobLock>>,
}

#[doc(hidden)]
pub async fn default_jobs(
    context: &GraphContext,
    clock: Clock,
) -> Result<Jobs, crate::ConfigError> {
    let settings = crate::__private::load_settings::<JobsSettings>(context)?;
    let jobs = Jobs(Arc::new(Scheduled {
        jobs: scafra_jobs::Jobs::new(clock, context.runtime()),
        settings: (*settings).clone(),
        names: Mutex::default(),
        problems: Mutex::default(),
    }));
    context.set_jobs(jobs.clone());
    crate::reports::jobs(context, &jobs);
    let checked = jobs.clone();
    context.before_start("jobs", Box::pin(async move { checked.check() }));
    let started = jobs.clone();
    context.when_ready(
        "jobs",
        Box::pin(async move {
            if started.0.settings.enabled {
                started.start();
            }
            Ok(())
        }),
    );
    Ok(jobs)
}

/// The lock in the main database of the application.
#[cfg(feature = "data")]
#[doc(hidden)]
pub async fn default_lock(
    context: &GraphContext,
    database: crate::Db,
) -> Result<Arc<dyn JobLock>, crate::DataError> {
    context
        .library_table(&database, "scafra_jobs", TABLE)
        .await?;
    Ok(Arc::new(DatabaseLock::new(database)))
}

impl Jobs {
    /// Adds a function with `#[scheduled]`.
    #[doc(hidden)]
    pub fn register(
        &self,
        function: Function,
        work: impl Fn() -> HookFuture + Send + Sync + 'static,
    ) {
        let name = function.name.to_owned();
        let mut names = lock(&self.0.names);
        if names.contains(&name) {
            lock(&self.0.problems).push(format!(
                "two jobs are named `{name}`; give one of them another with `name = \"...\"`"
            ));
            return;
        }
        names.push(name.clone());
        drop(names);
        let settings = self.0.settings.tasks.get(&name);
        if settings.and_then(|settings| settings.enabled) == Some(false) {
            tracing::info!(job = %name, "the configuration turned a job off");
            return;
        }
        match self.schedule(function.schedule, settings) {
            Ok(schedule) => {
                let job = Job::new(
                    JobSpec {
                        name,
                        schedule,
                        overlap: function.overlap,
                        missed: function.missed,
                    },
                    work,
                );
                self.add(match function.lock {
                    Some(lock) => job.with_lock(lock),
                    None => job,
                });
            }
            Err(problem) => lock(&self.0.problems).push(format!("jobs.tasks.{name}: {problem}")),
        }
    }

    fn schedule(
        &self,
        written: Written,
        settings: Option<&JobSettings>,
    ) -> Result<Schedule, String> {
        let none = JobSettings::default();
        let settings = settings.unwrap_or(&none);
        let zone = |written: Option<&str>| {
            settings
                .timezone
                .as_deref()
                .or(written)
                .unwrap_or(&self.0.settings.timezone)
                .to_owned()
        };
        let text = |error: ScheduleError| error.to_string();
        let written_zone = match written {
            Written::Cron(_, zone) => zone,
            _ => None,
        };
        match (&settings.cron, &settings.every, &settings.delay) {
            (Some(cron), None, None) => Schedule::cron(cron, &zone(written_zone)).map_err(text),
            (None, Some(every), None) => Schedule::every(duration(every)?).map_err(text),
            (None, None, Some(delay)) => Schedule::after(duration(delay)?).map_err(text),
            (None, None, None) => match written {
                Written::Cron(cron, own) => Schedule::cron(cron, &zone(own)),
                Written::Every(milliseconds) => {
                    Schedule::every(Duration::from_millis(milliseconds))
                }
                Written::After(milliseconds) => {
                    Schedule::after(Duration::from_millis(milliseconds))
                }
            }
            .map_err(text),
            _ => Err("set one of `cron`, `every` and `delay`".to_owned()),
        }
    }

    fn check(&self) -> Result<(), BoxError> {
        let names = lock(&self.0.names);
        let mut problems = std::mem::take(&mut *lock(&self.0.problems));
        for name in self.0.settings.tasks.keys() {
            if !names.contains(name) {
                problems.push(format!(
                    "jobs.tasks.{name}: there is no such job; the jobs are {}",
                    names.join(", ")
                ));
            }
        }
        if problems.is_empty() {
            return Ok(());
        }
        for problem in &problems {
            tracing::error!("{problem}");
        }
        Err(problems.join("; ").into())
    }
}

impl AsyncResource for Jobs {
    type ShutdownError = std::convert::Infallible;

    fn request_shutdown(&self, reason: ShutdownReason) {
        self.0.jobs.request_shutdown(reason);
    }

    async fn shutdown(
        &self,
        reason: ShutdownReason,
        policy: ShutdownPolicy,
    ) -> Result<(), Self::ShutdownError> {
        self.0.jobs.shutdown(reason, policy).await
    }
}

/// `30s`, `5m` or `1h`.
fn duration(text: &str) -> Result<Duration, String> {
    let split = text
        .find(|character: char| !character.is_ascii_digit())
        .unwrap_or(text.len());
    let (number, unit) = text.split_at(split);
    let factor = match unit {
        "ms" => Some(1),
        "s" => Some(1_000),
        "m" => Some(60_000),
        "h" => Some(3_600_000),
        _ => None,
    };
    factor
        .zip(number.parse::<u64>().ok())
        .and_then(|(factor, number)| number.checked_mul(factor))
        .map(Duration::from_millis)
        .ok_or_else(|| format!("`{text}` is not a time such as `30s`, `5m` or `1h`"))
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
