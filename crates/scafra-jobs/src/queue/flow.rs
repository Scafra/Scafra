//! Jobs that belong together: one after the other, and several at a time.

use std::{
    sync::Arc,
    time::{Duration, SystemTime},
};

use scafra_data::{after_commit, DataError, Driver, Fields};
use scafra_foundation::{
    clock::{from_millis, millis},
    tracecontext,
};

use super::{lock, new_id, transaction, Queue, QueuedJob};

/// The statements that make the table. `{text}` depends on the database.
pub const FLOW_TABLE: &str = "create table if not exists scafra_queue_flows (
    id varchar(100) not null primary key,
    name varchar(200) not null,
    state varchar(20) not null,
    steps bigint not null,
    current_step bigint not null,
    open_jobs bigint not null,
    done_jobs bigint not null,
    all_jobs bigint not null,
    failure_name varchar(200),
    failure_payload {text},
    last_error {text},
    created_at bigint not null,
    ended_at bigint
)";

/// How long the table has flows that have ended.
const KEPT: Duration = Duration::from_secs(7 * 24 * 3600);
/// Rows in one statement. A database limits the number of values.
const ROWS: usize = 50;
/// Between the flow and the number of the job, in the ID of a job. An ID
/// without it is that of an ordinary job.
const MARK: char = '~';

/// Jobs that run one after the other, or several at a time. See
/// [`Queue::start_flow`].
///
/// ```ignore
/// let flow = Flow::new("monthly invoices")
///     .then(&CloseBooks { month })
///     .then_all(customers.iter().map(|customer| MakeInvoice { month, customer }))
///     .then(&TellAccounting { month })
///     .on_failure(&TellSupport { month });
/// let id = queue.start_flow(flow).await?;
/// ```
#[derive(Debug, Default)]
#[must_use]
pub struct Flow {
    name: String,
    /// The name and the content of each job.
    steps: Vec<Vec<(&'static str, String)>>,
    failure: Option<(&'static str, String)>,
    priority: i32,
    error: Option<serde_json::Error>,
}

/// Finds a flow again. It can be saved and sent as text.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FlowId(pub String);

impl std::fmt::Display for FlowId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl Flow {
    /// A flow without jobs. The name is for people.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
        }
    }

    fn written<J: QueuedJob>(&mut self, job: &J) -> (&'static str, String) {
        let payload = serde_json::to_string(job).unwrap_or_else(|error| {
            self.error.get_or_insert(error);
            String::new()
        });
        (J::NAME, payload)
    }

    /// A job that runs when everything before it is done.
    pub fn then<J: QueuedJob>(self, job: &J) -> Self {
        self.then_all::<J>([job])
    }

    /// Jobs that run at the same time, when everything before them is done.
    pub fn then_all<J: QueuedJob>(
        mut self,
        jobs: impl IntoIterator<Item = impl std::borrow::Borrow<J>>,
    ) -> Self {
        let jobs = jobs.into_iter().map(|job| self.written(job.borrow()));
        let jobs = jobs.collect::<Vec<_>>();
        if !jobs.is_empty() {
            self.steps.push(jobs);
        }
        self
    }

    /// A job of another kind that runs at the same time as those before it.
    pub fn and<J: QueuedJob>(mut self, job: &J) -> Self {
        let job = self.written(job);
        match self.steps.last_mut() {
            Some(step) => step.push(job),
            None => self.steps.push(vec![job]),
        }
        self
    }

    /// Runs when a job has failed for the last time. The jobs after it wait
    /// until somebody asks for it again.
    pub fn on_failure<J: QueuedJob>(mut self, job: &J) -> Self {
        self.failure = Some(self.written(job));
        self
    }

    /// Higher numbers first. It is 0 for others.
    pub fn priority(mut self, priority: i32) -> Self {
        self.priority = priority;
        self
    }
}

/// How far a flow is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum FlowState {
    /// Its jobs wait or run.
    Running,
    /// Every job is done.
    Done,
    /// A job was given up. The others of its step still run.
    Failed,
    /// Somebody stopped it.
    Cancelled,
}

impl FlowState {
    /// The word in the database.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    fn parse(text: &str) -> Self {
        match text {
            "done" => Self::Done,
            "failed" => Self::Failed,
            "cancelled" => Self::Cancelled,
            _ => Self::Running,
        }
    }
}

/// A flow, also one that ended in the last seven days.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct FlowReport {
    /// Finds the flow again.
    pub id: FlowId,
    /// The name for people.
    pub name: String,
    /// How far it is.
    pub state: FlowState,
    /// The step that runs now, from 1.
    pub step: u32,
    /// How many steps there are.
    pub steps: u32,
    /// How many jobs are done.
    pub done: u64,
    /// How many jobs there are.
    pub total: u64,
    /// Why a job was given up.
    pub last_error: Option<String>,
    /// When it was started.
    pub created_at: SystemTime,
    /// When it was done or cancelled.
    pub ended_at: Option<SystemTime>,
}

impl FlowReport {
    /// How much is done, from 0 to 100.
    pub fn percent(&self) -> u8 {
        let done = self.done.min(self.total).saturating_mul(100);
        done.checked_div(self.total)
            .and_then(|percent| u8::try_from(percent).ok())
            .unwrap_or(100)
    }
}

const COLUMNS: &str = "id, name, state, steps, current_step, open_jobs, done_jobs, all_jobs, \
                       last_error, created_at, ended_at";

fn report<D: Driver>(row: &Fields<D>) -> Result<FlowReport, DataError> {
    let count = |name| Ok::<_, DataError>(u64::try_from(row.integer(name)?).unwrap_or(0));
    let steps = u32::try_from(row.integer("steps")?).unwrap_or(u32::MAX);
    let step = u32::try_from(row.integer("current_step")?).unwrap_or(u32::MAX);
    Ok(FlowReport {
        id: FlowId(row.text("id")?),
        name: row.text("name")?,
        state: FlowState::parse(&row.text("state")?),
        step: step.saturating_add(1).min(steps),
        steps,
        done: count("done_jobs")?,
        total: count("all_jobs")?,
        last_error: row.optional_text("last_error")?,
        created_at: from_millis(row.integer("created_at")?),
        ended_at: row.optional_integer("ended_at")?.map(from_millis),
    })
}

/// The flow that a job belongs to.
pub(super) fn flow_of(job: &str) -> Option<&str> {
    job.split_once(MARK).map(|(flow, _)| flow)
}

/// Why the work of a transaction is undone.
enum Undo {
    /// The job belongs to somebody else now.
    Gone,
    Data(DataError),
}

impl From<DataError> for Undo {
    fn from(error: DataError) -> Self {
        Self::Data(error)
    }
}

fn or_gone(result: Result<(), Undo>) -> Result<bool, DataError> {
    match result {
        Ok(()) => Ok(true),
        Err(Undo::Gone) => Ok(false),
        Err(Undo::Data(error)) => Err(error),
    }
}

impl<D: Driver> Queue<D> {
    /// Saves the jobs of a flow, in the transaction that is open if there is
    /// one. Those of the first step run as soon as there is a place for them.
    ///
    /// A job is done and the next step begins in one transaction, so nothing is
    /// lost or skipped when a process stops.
    pub async fn start_flow(&self, flow: Flow) -> Result<FlowId, DataError> {
        if let Some(error) = flow.error {
            return Err(DataError::Other(error.into()));
        }
        let id = new_id();
        let now = self.0.clock.now();
        let count = |number: usize| i64::try_from(number).unwrap_or(i64::MAX);
        let all = flow.steps.iter().map(Vec::len).sum::<usize>();
        let first = flow.steps.first().map_or(0, Vec::len);
        let (state, ended) = if all == 0 {
            (FlowState::Done, Some(millis(now)))
        } else {
            (FlowState::Running, None)
        };
        let (failure_name, failure_payload) =
            flow.failure.map_or((None, None), |(name, payload)| {
                (Some(name.to_owned()), Some(payload))
            });
        let (priority, trace) = (flow.priority, tracecontext::traceparent());
        transaction(async {
            self.0
                .database
                .statement(
                    "insert into scafra_queue_flows (id, name, state, steps, current_step, \
                     open_jobs, done_jobs, all_jobs, failure_name, failure_payload, created_at, \
                     ended_at) values (?, ?, ?, ?, 0, ?, 0, ?, ?, ?, ?, ?)",
                )
                .bind(id.as_str())
                .bind(flow.name)
                .bind(state.as_str())
                .bind(count(flow.steps.len()))
                .bind(count(first))
                .bind(count(all))
                .bind(failure_name)
                .bind(failure_payload)
                .bind(millis(now))
                .bind(ended)
                .execute()
                .await?;
            let jobs = flow.steps.iter().enumerate();
            let jobs = jobs.flat_map(|(step, jobs)| jobs.iter().map(move |job| (step, job)));
            let jobs = jobs.enumerate().collect::<Vec<_>>();
            for jobs in jobs.chunks(ROWS) {
                let rows = vec!["(?, ?, ?, ?, ?, ?, ?, ?, 0, 0, ?)"; jobs.len()].join(", ");
                let mut statement = self.0.database.statement(format!(
                    "insert into scafra_queue (id, name, payload, state, priority, run_at, \
                     created_at, trace, attempts, locked_until, locked_by) values {rows}"
                ));
                for (number, (step, (name, payload))) in jobs {
                    // One that is held has the step in `run_at` and the flow in
                    // `locked_by`, where the next step is found.
                    let (state, run_at, flow) = if *step == 0 {
                        ("waiting", millis(now), "")
                    } else {
                        ("held", count(*step), id.as_str())
                    };
                    statement = statement
                        .bind(format!("{id}{MARK}{number:06x}"))
                        .bind(*name)
                        .bind(payload.as_str())
                        .bind(state)
                        .bind(priority)
                        .bind(run_at)
                        .bind(millis(now))
                        .bind(trace.clone())
                        .bind(flow);
                }
                statement.execute().await?;
            }
            Ok::<_, DataError>(())
        })
        .await?;
        self.forget_flows().await;
        self.wake().await;
        Ok(FlowId(id))
    }

    /// How far a flow is. `None` a week after it has ended.
    pub async fn find_flow(&self, id: &FlowId) -> Result<Option<FlowReport>, DataError> {
        let row = self
            .0
            .database
            .statement(format!(
                "select {COLUMNS} from scafra_queue_flows where id = ?"
            ))
            .bind(id.0.as_str())
            .fetch_optional()
            .await?;
        row.as_ref().map(report).transpose()
    }

    /// The newest flows.
    pub async fn flows(&self, limit: u32) -> Result<Vec<FlowReport>, DataError> {
        let rows = self
            .0
            .database
            .statement(format!(
                "select {COLUMNS} from scafra_queue_flows order by created_at desc, id desc \
                 limit {limit}"
            ))
            .fetch_all()
            .await?;
        rows.iter().map(report).collect()
    }

    /// Runs the jobs of a flow again that were given up, and then the rest.
    /// Answers with the number of those jobs.
    pub async fn retry_flow(&self, id: &FlowId) -> Result<u64, DataError> {
        let again = transaction(async {
            let again = self
                .0
                .database
                .statement(
                    "update scafra_queue set state = 'waiting', attempts = 0, run_at = ? \
                     where state = 'failed' and id like ?",
                )
                .bind(self.0.clock.unix_millis())
                .bind(jobs_of(&id.0))
                .execute()
                .await?;
            self.resume_flow(&id.0).await?;
            Ok::<_, DataError>(again)
        })
        .await?;
        self.wake().await;
        Ok(again)
    }

    /// A flow goes on when none of its jobs is given up any more.
    pub(super) async fn resume_flow(&self, flow: &str) -> Result<(), DataError> {
        self.0
            .database
            .statement(
                "update scafra_queue_flows set state = 'running' \
                 where id = ? and state = 'failed' and not exists \
                 (select id from scafra_queue where state = 'failed' and id like ?)",
            )
            .bind(flow)
            .bind(jobs_of(flow))
            .execute()
            .await?;
        Ok(())
    }

    /// Stops a flow. Jobs that run are stopped as [`Queue::cancel`] does, and
    /// what is done stays done. `false` when it had ended.
    pub async fn cancel_flow(&self, id: &FlowId) -> Result<bool, DataError> {
        let cancelled = transaction(async {
            let cancelled = self
                .0
                .database
                .statement(
                    "update scafra_queue_flows set state = 'cancelled', ended_at = ? \
                     where id = ? and state in ('running', 'failed')",
                )
                .bind(self.0.clock.unix_millis())
                .bind(id.0.as_str())
                .execute()
                .await?;
            if cancelled == 0 {
                return Err(Undo::Gone);
            }
            self.0
                .database
                .statement("delete from scafra_queue where id like ?")
                .bind(jobs_of(&id.0))
                .execute()
                .await?;
            Ok(())
        });
        let cancelled = or_gone(cancelled.await)?;
        let stop = {
            let active = lock(&self.0.active);
            let running = active.iter();
            let running = running.filter(|(job, _)| cancelled && flow_of(job) == Some(&id.0));
            running
                .map(|(_, (_, stop))| Arc::clone(stop))
                .collect::<Vec<_>>()
        };
        after_commit(async move { stop.iter().for_each(|stop| stop.notify_one()) }).await;
        Ok(cancelled)
    }

    /// Removes a job of a flow that is done or cancelled, and begins the next
    /// step after the last one. `by` is the instance that has it. `false` when
    /// it has no such job.
    pub(super) async fn finish_in_flow(
        &self,
        id: &str,
        flow: &str,
        by: Option<&str>,
    ) -> Result<bool, DataError> {
        let done = transaction(async {
            // The row of the flow goes first everywhere, so nobody waits for
            // each other. It makes those that finish together take turns.
            self.0
                .database
                .statement(
                    "update scafra_queue_flows set done_jobs = done_jobs + 1, \
                     open_jobs = open_jobs - 1 where id = ?",
                )
                .bind(flow)
                .execute()
                .await?;
            let removed = match by {
                Some(by) => self
                    .0
                    .database
                    .statement("delete from scafra_queue where id = ? and locked_by = ?")
                    .bind(id)
                    .bind(by),
                // One that is held is not counted as open yet.
                None => self
                    .0
                    .database
                    .statement("delete from scafra_queue where id = ? and state <> 'held'")
                    .bind(id),
            };
            if removed.execute().await? == 0 {
                return Err(Undo::Gone);
            }
            self.next_step(flow).await?;
            Ok(())
        });
        let done = or_gone(done.await)?;
        self.wake().await;
        Ok(done)
    }

    async fn next_step(&self, flow: &str) -> Result<(), DataError> {
        let row = self
            .0
            .database
            .statement("select steps, current_step, open_jobs from scafra_queue_flows where id = ?")
            .bind(flow)
            .fetch_optional()
            .await?;
        let Some(row) = row else {
            return Ok(());
        };
        if row.integer("open_jobs")? > 0 {
            return Ok(());
        }
        let now = self.0.clock.unix_millis();
        let steps = row.integer("steps")?;
        for step in row.integer("current_step")? + 1..steps {
            let begun = self
                .0
                .database
                .statement(
                    "update scafra_queue set state = 'waiting', run_at = ?, locked_by = '' \
                     where state = 'held' and locked_by = ? and run_at = ?",
                )
                .bind(now)
                .bind(flow)
                .bind(step)
                .execute()
                .await?;
            // Every job of a step can have been cancelled.
            if begun > 0 {
                self.0
                    .database
                    .statement(
                        "update scafra_queue_flows set current_step = ?, open_jobs = ? where id = ?",
                    )
                    .bind(step)
                    .bind(i64::try_from(begun).unwrap_or(i64::MAX))
                    .bind(flow)
                    .execute()
                    .await?;
                return Ok(());
            }
        }
        self.0
            .database
            .statement(
                "update scafra_queue_flows set state = 'done', current_step = ?, ended_at = ? \
                 where id = ?",
            )
            .bind(steps - 1)
            .bind(now)
            .bind(flow)
            .execute()
            .await?;
        Ok(())
    }

    /// Says in the flow that a job was given up, and adds the job for that.
    pub(super) async fn fail_flow(&self, flow: &str, error: &str) -> Result<(), DataError> {
        let failed = self
            .0
            .database
            .statement(
                "update scafra_queue_flows set state = 'failed', last_error = ? \
                 where id = ? and state = 'running'",
            )
            .bind(error)
            .bind(flow)
            .execute()
            .await?;
        // Another job can have failed before.
        if failed == 0 {
            return Ok(());
        }
        let row = self
            .0
            .database
            .statement("select failure_name, failure_payload from scafra_queue_flows where id = ?")
            .bind(flow)
            .fetch_optional()
            .await?;
        let Some(row) = row else {
            return Ok(());
        };
        if let (Some(name), Some(payload)) = (
            row.optional_text("failure_name")?,
            row.optional_text("failure_payload")?,
        ) {
            let id = new_id();
            self.insert(&id, &name, payload, super::QueueOptions::new())
                .execute()
                .await?;
            self.wake().await;
        }
        Ok(())
    }

    async fn forget_flows(&self) {
        let old = self.0.clock.now().checked_sub(KEPT).map_or(0, millis);
        let removed = self
            .0
            .database
            .statement("delete from scafra_queue_flows where ended_at < ?")
            .bind(old)
            .execute()
            .await;
        if let Err(error) = removed {
            tracing::warn!(%error, "old flows could not be removed");
        }
    }

    /// The job in a group that is due next would otherwise wait for the poll.
    pub(super) async fn wake(&self) {
        let queue = self.clone();
        after_commit(async move { queue.0.new.notify_one() }).await;
    }
}

/// For `like`. An ID has no letter with a meaning there.
fn jobs_of(flow: &str) -> String {
    format!("{flow}{MARK}%")
}
