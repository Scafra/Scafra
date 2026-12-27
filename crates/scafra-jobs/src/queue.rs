//! Work that is saved in the database until it is done.

use std::{
    collections::{BTreeMap, BTreeSet},
    convert::Infallible,
    hash::{BuildHasher, RandomState},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, MutexGuard, OnceLock, PoisonError, RwLock, Weak,
    },
    time::{Duration, Instant, SystemTime},
};

use scafra_core::{AsyncResource, BoxError, HookFuture};
use scafra_data::{after_commit, DataError, Db, DefaultDriver, Driver, Fields, Statement};
use scafra_foundation::{
    clock::{from_millis, millis, Clock},
    current,
    metrics::{Counter, Histogram},
    tracecontext, AppRuntime, ShutdownPolicy, ShutdownReason,
};
use sha2::{Digest, Sha256};
use tokio::{
    sync::{watch, Notify},
    task::JoinSet,
};
use tracing::Instrument;

mod flow;

pub use flow::{Flow, FlowId, FlowReport, FlowState, FLOW_TABLE};

/// The statements that make the table. `{text}` depends on the database.
pub const QUEUE_TABLE: &str = "create table if not exists scafra_queue (
    id varchar(100) not null primary key,
    name varchar(200) not null,
    payload {text} not null,
    state varchar(20) not null,
    priority bigint not null,
    run_at bigint not null,
    created_at bigint not null,
    attempts bigint not null,
    locked_until bigint not null,
    locked_by varchar(100) not null,
    last_error {text},
    trace varchar(100)
);
create index scafra_queue_next on scafra_queue (state, priority, run_at)";

/// A process that disappears loses its jobs after this time.
const LEASE: Duration = Duration::from_secs(30);
const HEARTBEAT: Duration = Duration::from_secs(5);
const LONGEST_DELAY: Duration = Duration::from_secs(3_600);

/// A type that a function with `#[job]` takes, which is what implements it.
pub trait QueuedJob:
    serde::Serialize + serde::de::DeserializeOwned + Send + Sync + 'static
{
    /// The name in the table of jobs.
    const NAME: &'static str;
}

/// Finds a job again. It can be saved and sent as text.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct JobId(pub String);

impl std::fmt::Display for JobId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// When a job runs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct QueueOptions {
    delay: Duration,
    at: Option<SystemTime>,
    priority: i32,
}

impl QueueOptions {
    /// Runs now, with priority 0.
    pub const fn new() -> Self {
        Self {
            delay: Duration::ZERO,
            at: None,
            priority: 0,
        }
    }

    /// Not before this much time has passed.
    pub const fn delay(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }

    /// Not before this time.
    pub const fn at(mut self, time: SystemTime) -> Self {
        self.at = Some(time);
        self
    }

    /// Higher numbers first. It is 0 for others.
    pub const fn priority(mut self, priority: i32) -> Self {
        self.priority = priority;
        self
    }
}

/// What a job in the queue does now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum QueueState {
    /// It waits for its time or for a free place.
    Waiting,
    /// An instance does it.
    Running,
    /// Given up after the last attempt.
    Failed,
    /// It belongs to a [`Flow`], and waits for the jobs before it.
    Held,
}

impl QueueState {
    /// The word in the database.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Running => "running",
            Self::Failed => "failed",
            Self::Held => "held",
        }
    }

    fn parse(text: &str) -> Self {
        match text {
            "running" => Self::Running,
            "failed" => Self::Failed,
            "held" => Self::Held,
            _ => Self::Waiting,
        }
    }
}

/// A job that is not done yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedReport {
    /// Finds the job again.
    pub id: JobId,
    /// The name of the function.
    pub name: String,
    /// What the function gets, as JSON.
    pub payload: String,
    /// What it does now.
    pub state: QueueState,
    /// Higher runs first.
    pub priority: i64,
    /// When it may run.
    pub run_at: SystemTime,
    /// When it was added.
    pub created_at: SystemTime,
    /// How often it was tried.
    pub attempts: u32,
    /// Why it failed the last time.
    pub last_error: Option<String>,
}

/// How many jobs there are.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct QueueCounts {
    /// Those that wait.
    pub waiting: i64,
    /// Those that run.
    pub running: i64,
    /// Those that were given up.
    pub failed: i64,
    /// Those that wait for others in their flow.
    pub held: i64,
}

/// What jobs get when they ask for nothing else.
#[derive(Debug, Clone, Copy)]
pub struct QueueLimits {
    /// Jobs that this instance runs at a time.
    pub concurrency: usize,
    /// How often a job is tried again.
    pub retries: u32,
    /// Before the first retry. It doubles, up to one hour.
    pub retry_delay: Duration,
    /// How often the table is read for jobs that other instances added.
    pub poll: Duration,
}

/// How the jobs of one name run.
#[derive(Debug, Clone, Copy, Default)]
pub struct QueueSpec {
    /// How often it is tried again.
    pub retries: Option<u32>,
    /// How many run at the same time in this process.
    pub concurrency: Option<usize>,
    /// How long one may take.
    pub timeout: Option<Duration>,
}

type Work = Arc<dyn Fn(&str) -> Result<HookFuture, BoxError> + Send + Sync>;

#[derive(Clone)]
struct Handler {
    name: &'static str,
    spec: QueueSpec,
    work: Work,
}

/// A job that this instance runs.
struct Taken {
    id: String,
    payload: String,
    attempt: u32,
    /// Of the one who added it.
    trace: Option<String>,
}

struct Inner<D: Driver> {
    database: Db<D>,
    clock: Clock,
    limits: QueueLimits,
    handlers: RwLock<BTreeMap<&'static str, Handler>>,
    /// Each running job, with what cancels it.
    active: Mutex<BTreeMap<String, (&'static str, Arc<Notify>)>>,
    running: Mutex<JoinSet<()>>,
    stopping: watch::Sender<bool>,
    new: Notify,
    instance: String,
    runs: Counter,
    duration: Histogram,
    application: Weak<AppRuntime>,
}

/// Jobs that survive a restart. Each one runs at least once: a process that
/// stops in the middle leaves it to the next one.
pub struct Queue<D: Driver = DefaultDriver>(Arc<Inner<D>>);

impl<D: Driver> Clone for Queue<D> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// [`scafra_data::unit_of_work`] on the heap. What it needs is large, and would
/// otherwise be part of every function that calls the queue.
async fn transaction<T, E: From<DataError>>(
    work: impl std::future::Future<Output = Result<T, E>> + Send,
) -> Result<T, E> {
    Box::pin(scafra_data::unit_of_work(work)).await
}

fn new_id() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    static PROCESS: OnceLock<u64> = OnceLock::new();
    let process = PROCESS.get_or_init(|| RandomState::new().hash_one(std::process::id()));
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    format!(
        "{:012x}-{process:016x}-{number:x}",
        millis(SystemTime::now())
    )
}

/// The same for the same job, in every instance.
fn unique_id(name: &str, key: &str) -> String {
    let hash = Sha256::new()
        .chain_update(name)
        .chain_update([0])
        .chain_update(key)
        .finalize();
    let hash = hash.iter().map(|byte| format!("{byte:02x}"));
    format!("once-{}", hash.collect::<String>())
}

fn written<J: QueuedJob>(job: &J) -> Result<String, DataError> {
    serde_json::to_string(job).map_err(|error| DataError::Other(error.into()))
}

const COLUMNS: &str =
    "id, name, payload, state, priority, run_at, created_at, attempts, last_error";

fn report<D: Driver>(row: &Fields<D>) -> Result<QueuedReport, DataError> {
    let state = QueueState::parse(&row.text("state")?);
    // One that is held has no time yet.
    let run_at = match state {
        QueueState::Held => "created_at",
        _ => "run_at",
    };
    Ok(QueuedReport {
        id: JobId(row.text("id")?),
        name: row.text("name")?,
        payload: row.text("payload")?,
        state,
        priority: row.integer("priority")?,
        run_at: from_millis(row.integer(run_at)?),
        created_at: from_millis(row.integer("created_at")?),
        attempts: u32::try_from(row.integer("attempts")?).unwrap_or(u32::MAX),
        last_error: row.optional_text("last_error")?,
    })
}

impl<D: Driver> Queue<D> {
    /// A queue in this database.
    pub fn new(
        database: Db<D>,
        clock: Clock,
        limits: QueueLimits,
        application: &Arc<AppRuntime>,
    ) -> Self {
        let metrics = application.metrics();
        Self(Arc::new(Inner {
            database,
            clock,
            limits,
            handlers: RwLock::default(),
            active: Mutex::default(),
            running: Mutex::new(JoinSet::new()),
            stopping: watch::Sender::new(false),
            new: Notify::new(),
            instance: new_id(),
            runs: metrics.counter("scafra.queue.runs", "Runs of jobs from the queue."),
            duration: metrics.histogram(
                "scafra.queue.duration",
                "Time that a job from the queue takes.",
            ),
            application: Arc::downgrade(application),
        }))
    }

    /// `false` when there is a function for this name already.
    pub fn handle<J: QueuedJob>(
        &self,
        spec: QueueSpec,
        work: impl Fn(Arc<J>) -> HookFuture + Send + Sync + 'static,
    ) -> bool {
        let handler = Handler {
            name: J::NAME,
            spec,
            work: Arc::new(move |payload| Ok(work(Arc::new(serde_json::from_str(payload)?)))),
        };
        let mut handlers = self
            .0
            .handlers
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        handlers.insert(J::NAME, handler).is_none()
    }

    fn handlers(&self) -> Vec<Handler> {
        let handlers = self
            .0
            .handlers
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        handlers.values().cloned().collect()
    }

    /// Saves a job, in the transaction that is open if there is one. It runs as
    /// soon as there is a place for it.
    pub async fn add<J: QueuedJob>(&self, job: &J) -> Result<JobId, DataError> {
        self.add_with(job, QueueOptions::new()).await
    }

    /// Saves a job that waits, or that goes before others.
    pub async fn add_with<J: QueuedJob>(
        &self,
        job: &J,
        options: QueueOptions,
    ) -> Result<JobId, DataError> {
        let id = new_id();
        self.insert(&id, J::NAME, written(job)?, options)
            .execute()
            .await?;
        self.wake().await;
        Ok(JobId(id))
    }

    /// Saves a job unless there is one with the same key, that is not done yet.
    /// `None` when there is.
    ///
    /// The key is among the jobs of this type, such as the number of a customer.
    /// A job that was given up is replaced by this one.
    pub async fn add_once<J: QueuedJob>(
        &self,
        job: &J,
        key: &str,
        options: QueueOptions,
    ) -> Result<Option<JobId>, DataError> {
        let id = unique_id(J::NAME, key);
        let payload = written(job)?;
        let now = millis(self.0.clock.now());
        let added = self
            .0
            .database
            .insert_if_missing(
                "scafra_queue",
                "id, name, payload, state, priority, run_at, created_at, trace, attempts, \
                 locked_until, locked_by",
                "?, ?, ?, 'waiting', ?, ?, ?, ?, 0, 0, ''",
            )
            .bind(id.as_str())
            .bind(J::NAME)
            .bind(payload.as_str())
            .bind(options.priority)
            .bind(self.run_at(options))
            .bind(now)
            .bind(tracecontext::traceparent())
            .execute()
            .await?;
        let added = if added == 0 {
            self.0
                .database
                .statement(
                    "update scafra_queue set state = 'waiting', attempts = 0, payload = ?, \
                     priority = ?, run_at = ?, created_at = ?, trace = ? \
                     where id = ? and state = 'failed'",
                )
                .bind(payload)
                .bind(options.priority)
                .bind(self.run_at(options))
                .bind(now)
                .bind(tracecontext::traceparent())
                .bind(id.as_str())
                .execute()
                .await?
        } else {
            added
        };
        self.wake().await;
        Ok((added > 0).then_some(JobId(id)))
    }

    fn run_at(&self, options: QueueOptions) -> i64 {
        millis(options.at.unwrap_or(self.0.clock.now()) + options.delay)
    }

    fn insert(
        &self,
        id: &str,
        name: &str,
        payload: String,
        options: QueueOptions,
    ) -> Statement<'_, D> {
        self.0
            .database
            .statement(
                "insert into scafra_queue (id, name, payload, state, priority, run_at, \
                 created_at, trace, attempts, locked_until, locked_by) \
                 values (?, ?, ?, 'waiting', ?, ?, ?, ?, 0, 0, '')",
            )
            .bind(id)
            .bind(name)
            .bind(payload)
            .bind(options.priority)
            .bind(self.run_at(options))
            .bind(self.0.clock.unix_millis())
            .bind(tracecontext::traceparent())
    }

    /// `None` when the job is done, or was cancelled.
    pub async fn find(&self, id: &JobId) -> Result<Option<QueuedReport>, DataError> {
        let row = self
            .0
            .database
            .statement(format!("select {COLUMNS} from scafra_queue where id = ?"))
            .bind(id.0.as_str())
            .fetch_optional()
            .await?;
        row.as_ref().map(report).transpose()
    }

    /// The jobs in one state, the next one first.
    pub async fn list(
        &self,
        state: QueueState,
        limit: u32,
    ) -> Result<Vec<QueuedReport>, DataError> {
        let rows = self
            .0
            .database
            .statement(format!(
                "select {COLUMNS} from scafra_queue where state = ? \
                 order by priority desc, run_at, id limit {limit}"
            ))
            .bind(state.as_str())
            .fetch_all()
            .await?;
        rows.iter().map(report).collect()
    }

    /// Counts the jobs.
    pub async fn counts(&self) -> Result<QueueCounts, DataError> {
        let rows = self
            .0
            .database
            .statement("select state, count(*) as jobs from scafra_queue group by state")
            .fetch_all()
            .await?;
        let mut counts = QueueCounts::default();
        for row in rows {
            let count = row.integer("jobs")?;
            match QueueState::parse(&row.text("state")?) {
                QueueState::Waiting => counts.waiting = count,
                QueueState::Running => counts.running = count,
                QueueState::Failed => counts.failed = count,
                QueueState::Held => counts.held = count,
            }
        }
        Ok(counts)
    }

    /// Removes a job. One that runs is stopped at the next place where it
    /// waits; in another instance that takes up to five seconds. `false` when
    /// the job is done already.
    ///
    /// A flow goes on as if the job were done. A job in a later step can only be
    /// cancelled with its flow.
    pub async fn cancel(&self, id: &JobId) -> Result<bool, DataError> {
        let removed = match flow::flow_of(&id.0) {
            Some(flow) => {
                let removed = self.finish_in_flow(&id.0, flow, None).await?;
                self.resume_flow(flow).await?;
                removed
            }
            None => {
                let removed = self
                    .0
                    .database
                    .statement("delete from scafra_queue where id = ?")
                    .bind(id.0.as_str())
                    .execute()
                    .await?;
                removed == 1
            }
        };
        let stop = lock(&self.0.active)
            .get(&id.0)
            .map(|(_, stop)| Arc::clone(stop));
        if let Some(stop) = stop {
            after_commit(async move { stop.notify_one() }).await;
        }
        Ok(removed)
    }

    /// Runs a job now that failed, or that waits for its time. It has all its
    /// attempts again.
    pub async fn retry(&self, id: &JobId) -> Result<bool, DataError> {
        let changed = self
            .0
            .database
            .statement(
                "update scafra_queue set state = 'waiting', attempts = 0, run_at = ? \
                 where id = ? and state in ('waiting', 'failed')",
            )
            .bind(self.0.clock.unix_millis())
            .bind(id.0.as_str())
            .execute()
            .await?;
        if let Some(flow) = flow::flow_of(&id.0) {
            self.resume_flow(flow).await?;
        }
        self.wake().await;
        Ok(changed == 1)
    }

    /// Runs every job again that was given up, or those of one name. Answers with
    /// their number.
    pub async fn retry_failed(&self, name: Option<&str>) -> Result<u64, DataError> {
        let of_name = if name.is_some() { " and name = ?" } else { "" };
        let failed = self.0.database.statement(format!(
            "select id from scafra_queue where state = 'failed'{of_name}"
        ));
        let failed = match name {
            Some(name) => failed.bind(name),
            None => failed,
        };
        let mut flows = BTreeSet::new();
        for row in failed.fetch_all().await? {
            flows.extend(flow::flow_of(&row.text("id")?).map(str::to_owned));
        }
        let again = transaction(async {
            let again = self
                .0
                .database
                .statement(format!(
                    "update scafra_queue set state = 'waiting', attempts = 0, run_at = ? \
                     where state = 'failed'{of_name}"
                ))
                .bind(self.0.clock.unix_millis());
            let again = match name {
                Some(name) => again.bind(name),
                None => again,
            };
            let again = again.execute().await?;
            for flow in &flows {
                self.resume_flow(flow).await?;
            }
            Ok::<_, DataError>(again)
        })
        .await?;
        self.wake().await;
        Ok(again)
    }

    /// Gives a job that waits another time and another priority. `false` when it
    /// does not wait.
    pub async fn change(&self, id: &JobId, options: QueueOptions) -> Result<bool, DataError> {
        let run_at = self.run_at(options);
        let changed = self
            .0
            .database
            .statement(
                "update scafra_queue set run_at = ?, priority = ? \
                 where id = ? and state = 'waiting'",
            )
            .bind(run_at)
            .bind(options.priority)
            .bind(id.0.as_str())
            .execute()
            .await?;
        self.wake().await;
        Ok(changed == 1)
    }

    /// Whether a job is due, or runs.
    pub async fn is_busy(&self) -> Result<bool, DataError> {
        if !lock(&self.0.active).is_empty() {
            return Ok(true);
        }
        if self.handlers().is_empty() {
            return Ok(false);
        }
        let due = self
            .0
            .database
            .statement(
                "select id from scafra_queue \
                 where state = 'running' or (state = 'waiting' and run_at <= ?) limit 1",
            )
            .bind(self.0.clock.unix_millis())
            .independent()
            .fetch_all()
            .await?;
        Ok(!due.is_empty())
    }

    /// Runs jobs from now on.
    pub fn start(&self) {
        let queue = self.clone();
        self.spawn(async move { queue.follow().await });
    }

    fn spawn(&self, work: impl std::future::Future<Output = ()> + Send + 'static) {
        let mut running = lock(&self.0.running);
        if *self.0.stopping.borrow() {
            return;
        }
        while running.try_join_next().is_some() {}
        running.spawn(work);
    }

    async fn follow(self) {
        let mut stopping = self.0.stopping.subscribe();
        let mut wait = self.0.limits.poll;
        while !*stopping.borrow() {
            // Not a trace once a second.
            let quiet = tracing::subscriber::NoSubscriber::default();
            let taken = tracing::instrument::WithSubscriber::with_subscriber(self.take(), quiet);
            let next = match taken.await {
                Ok(next) => {
                    wait = self.0.limits.poll;
                    next
                }
                Err(error) => {
                    wait = (wait * 2).min(Duration::from_secs(30));
                    tracing::warn!(%error, ?wait, "the queue could not be read");
                    None
                }
            };
            let next = async {
                match next {
                    Some(time) => self.0.clock.sleep_until(from_millis(time)).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                () = self.0.new.notified() => {}
                () = next => {}
                () = tokio::time::sleep(wait) => {}
                _ = stopping.wait_for(|stopping| *stopping) => {}
            }
        }
    }

    /// Starts what is due, and answers when the next job is.
    async fn take(&self) -> Result<Option<i64>, DataError> {
        let handlers = self.handlers();
        let (total, mut running) = {
            let active = lock(&self.0.active);
            let mut running = BTreeMap::<&str, usize>::new();
            for (name, _) in active.values() {
                *running.entry(name).or_default() += 1;
            }
            (active.len(), running)
        };
        let mut free = self.0.limits.concurrency.saturating_sub(total);
        let open = handlers
            .iter()
            .filter(|handler| {
                let limit = handler.spec.concurrency.unwrap_or(usize::MAX);
                running.get(handler.name).copied().unwrap_or(0) < limit
            })
            .collect::<Vec<_>>();
        // A job that ends asks again.
        if free == 0 || open.is_empty() {
            return Ok(None);
        }
        let now = self.0.clock.unix_millis();
        let names = vec!["?"; open.len()].join(", ");
        let mut statement = self
            .0
            .database
            .statement(format!(
                "select id, name, payload, attempts, state, locked_until, trace from scafra_queue \
                 where ((state = 'waiting' and run_at <= ?) or (state = 'running' and locked_until <= ?)) \
                 and name in ({names}) order by priority desc, run_at, id limit {}",
                free.saturating_mul(4).min(500)
            ))
            .bind(now)
            .bind(now);
        for handler in &open {
            statement = statement.bind(handler.name);
        }
        let due = statement.fetch_all().await?;
        for row in &due {
            let name = row.text("name")?;
            let Some(handler) = open.iter().find(|handler| handler.name == name) else {
                continue;
            };
            let running = running.entry(handler.name).or_default();
            if free == 0 {
                return Ok(None);
            }
            if *running >= handler.spec.concurrency.unwrap_or(usize::MAX) {
                continue;
            }
            let id = row.text("id")?;
            // Its lock can run out while the process sleeps.
            if lock(&self.0.active).contains_key(&id) {
                continue;
            }
            let taken = self
                .0
                .database
                .statement(
                    "update scafra_queue set state = 'running', attempts = attempts + 1, \
                     locked_until = ?, locked_by = ? where id = ? and state = ? and locked_until = ?",
                )
                .bind(self.lease())
                .bind(self.0.instance.as_str())
                .bind(id.as_str())
                .bind(row.text("state")?)
                .bind(row.integer("locked_until")?)
                .execute()
                .await?;
            // Otherwise another instance was faster.
            if taken == 1 {
                free -= 1;
                *running += 1;
                let attempt = u32::try_from(row.integer("attempts")?).unwrap_or(0) + 1;
                let retries = handler.spec.retries.unwrap_or(self.0.limits.retries);
                if attempt > retries.saturating_add(1) {
                    let error = "the process stopped each time that the job ran";
                    tracing::error!(job = handler.name, id, error, "a job is given up");
                    self.fail(&id, attempt, false, error).await?;
                    continue;
                }
                let job = Taken {
                    id,
                    payload: row.text("payload")?,
                    attempt,
                    trace: row.optional_text("trace")?,
                };
                self.begin((*handler).clone(), job);
            }
        }
        if free == 0 {
            return Ok(None);
        }
        let next = self
            .0
            .database
            .statement(
                "select min(run_at) as next from scafra_queue where state = 'waiting' and run_at > ?",
            )
            .bind(now)
            .fetch_optional()
            .await?;
        next.map_or(Ok(None), |row| row.optional_integer("next"))
    }

    fn lease(&self) -> i64 {
        millis(self.0.clock.now() + LEASE)
    }

    fn begin(&self, handler: Handler, job: Taken) {
        let stop = Arc::new(Notify::new());
        lock(&self.0.active).insert(job.id.clone(), (handler.name, Arc::clone(&stop)));
        let queue = self.clone();
        self.spawn(async move {
            let _active = Active(&queue, &job.id);
            queue.run(&handler, &job, &stop).await;
        });
    }

    async fn run(&self, handler: &Handler, job: &Taken, stop: &Notify) {
        let (id, attempt) = (job.id.as_str(), job.attempt);
        let name = handler.name;
        let started = Instant::now();
        let log = tracing::info_span!("job", job.name = name, job.id = id);
        let trace = tracing::trace_span!(
            target: "scafra::trace",
            "job",
            otel.name = %format_args!("job {name}"),
            otel.kind = "consumer",
            otel.status_code = tracing::field::Empty,
            scafra.job.name = name,
            scafra.job.id = id,
            scafra.job.attempt = attempt,
            error.type = tracing::field::Empty,
        );
        tracecontext::continue_trace(&trace, job.trace.as_deref(), None);
        let application = self.0.application.upgrade();
        let work = (handler.work)(&job.payload);
        let hopeless = work.is_err();
        let work = async move {
            let work = work?;
            match application {
                Some(application) => current::within(application, work).await,
                None => work.await,
            }
        };
        let limit = handler.spec.timeout;
        let mut task = AbortOnDrop(tokio::spawn(
            async move {
                let result = match limit {
                    Some(limit) => tokio::time::timeout(limit, work)
                        .await
                        .unwrap_or_else(|_| Err(format!("it took longer than {limit:?}").into())),
                    None => work.await,
                };
                result.map_err(|error| error.to_string())
            }
            // The trace is the inner one, so that the statements belong to it.
            .instrument(trace.clone())
            .instrument(log.clone()),
        ));
        let result = loop {
            tokio::select! {
                result = &mut task.0 => break match result {
                    Ok(result) => result,
                    Err(error) => Err(crate::runner::panic_text(error)),
                },
                () = stop.notified() => {
                    tracing::info!(job = name, id, "a job was cancelled");
                    return;
                }
                () = tokio::time::sleep(HEARTBEAT) => {
                    if !self.keep(id).await {
                        tracing::warn!(job = name, id, "a job was cancelled, or belongs to another instance now");
                        return;
                    }
                }
            }
        };
        let elapsed = started.elapsed();
        let outcome = if result.is_ok() { "ok" } else { "error" };
        let labels = [("scafra.job.name", name), ("outcome", outcome)];
        self.0.runs.add(1, &labels);
        self.0.duration.record(elapsed, &labels);
        let saved = match result {
            Ok(()) => self.finish(id).await,
            Err(error) => {
                trace.record("otel.status_code", "error");
                trace.record("error.type", "job_failed");
                let retries = handler.spec.retries.unwrap_or(self.0.limits.retries);
                let again = !hopeless && attempt <= retries;
                log.in_scope(|| {
                    if again {
                        tracing::warn!(job = name, attempt, %error, "a job failed, and is tried again");
                    } else {
                        tracing::error!(job = name, attempt, %error, "a job failed, and is given up");
                    }
                });
                self.fail(id, attempt, again, &error).await
            }
        };
        if let Err(error) = saved {
            tracing::error!(job = name, id, %error, "what became of a job could not be saved, so it runs again");
        }
    }

    /// `false` when the job is not ours any more.
    async fn keep(&self, id: &str) -> bool {
        let kept = self
            .0
            .database
            .statement("update scafra_queue set locked_until = ? where id = ? and locked_by = ?")
            .bind(self.lease())
            .bind(id)
            .bind(self.0.instance.as_str())
            .execute()
            .await;
        match kept {
            Ok(rows) => rows == 1,
            Err(error) => {
                // The lease is longer than several of these.
                tracing::warn!(%error, "the lock of a job could not be extended");
                true
            }
        }
    }

    async fn finish(&self, id: &str) -> Result<(), DataError> {
        if let Some(flow) = flow::flow_of(id) {
            let by = Some(self.0.instance.as_str());
            self.finish_in_flow(id, flow, by).await?;
            return Ok(());
        }
        self.0
            .database
            .statement("delete from scafra_queue where id = ? and locked_by = ?")
            .bind(id)
            .bind(self.0.instance.as_str())
            .execute()
            .await?;
        Ok(())
    }

    async fn fail(
        &self,
        id: &str,
        attempt: u32,
        again: bool,
        error: &str,
    ) -> Result<(), DataError> {
        let delay = self
            .0
            .limits
            .retry_delay
            .saturating_mul(2_u32.saturating_pow(attempt.saturating_sub(1)))
            .min(LONGEST_DELAY);
        let state = if again {
            QueueState::Waiting
        } else {
            QueueState::Failed
        };
        let save = async {
            // The row of the flow goes first, as everywhere.
            if let (false, Some(flow)) = (again, flow::flow_of(id)) {
                self.fail_flow(flow, error).await?;
            }
            self.0
                .database
                .statement(
                    "update scafra_queue set state = ?, run_at = ?, locked_until = 0, \
                     locked_by = '', last_error = ? where id = ? and locked_by = ?",
                )
                .bind(state.as_str())
                .bind(millis(self.0.clock.now() + delay))
                .bind(error)
                .bind(id)
                .bind(self.0.instance.as_str())
                .execute()
                .await?;
            Ok::<_, DataError>(())
        };
        if again {
            save.await
        } else {
            transaction(save).await
        }
    }

    /// Gives jobs back that this instance does not finish.
    async fn give_back(&self) -> Result<(), DataError> {
        self.0
            .database
            .statement(
                "update scafra_queue set state = 'waiting', locked_until = 0, locked_by = '', \
                 attempts = attempts - 1 where state = 'running' and locked_by = ?",
            )
            .bind(self.0.instance.as_str())
            .execute()
            .await?;
        Ok(())
    }
}

/// Leaves the list of running jobs, also when the job panics or is stopped.
struct Active<'a, D: Driver>(&'a Queue<D>, &'a str);

impl<D: Driver> Drop for Active<'_, D> {
    fn drop(&mut self) {
        lock(&self.0 .0.active).remove(self.1);
        self.0 .0.new.notify_one();
    }
}

struct AbortOnDrop<T>(tokio::task::JoinHandle<T>);

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl<D: Driver> AsyncResource for Queue<D> {
    type ShutdownError = Infallible;

    fn request_shutdown(&self, _reason: ShutdownReason) {
        let _running = lock(&self.0.running);
        self.0.stopping.send_replace(true);
    }

    /// Jobs that have begun may finish within the grace period. The others go
    /// back to the queue.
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
            tracing::warn!("jobs did not finish in time, and run again after the next start");
            running.shutdown().await;
            let given = tokio::time::timeout(Duration::from_secs(2), self.give_back()).await;
            if !matches!(given, Ok(Ok(()))) {
                tracing::warn!("they wait until their lock has run out");
            }
        }
        Ok(())
    }
}
