//! Jobs that are saved until they are done.
//!
//! ```ignore
//! #[derive(Serialize, Deserialize)]
//! pub struct MakeReport { pub customer: CustomerId }
//!
//! #[job(retries = 5, timeout = "10m")]
//! async fn make_report(work: &MakeReport, reports: Arc<Reports>) -> Result<(), ReportError> { ... }
//!
//! // Somewhere else. In a transaction, the job is saved with the rest.
//! let id = self.queue.add(&MakeReport { customer }).await?;
//! ```
//!
//! | Option | Meaning |
//! |---|---|
//! | `retries = 5` | how often it runs again when it fails; `jobs.queue.retries` otherwise |
//! | `timeout = "10m"` | a longer run is stopped, and counts as an error |
//! | `concurrency = 2` | runs at a time in this instance |
//! | `name = "..."` | the name in the table; otherwise that of the function |
//!
//! The queue is a table in the main database of the application, and nothing
//! else is needed. Instances share the work. When one disappears, another takes
//! its jobs after half a minute, so a job can run twice: write it so that this
//! does no harm, or use a transaction.
//!
//! `queue.add_once` adds a job unless the same one waits already. A [`Flow`] has
//! jobs that run one after the other, and groups that run at the same time:
//!
//! ```ignore
//! let flow = Flow::new("monthly invoices")
//!     .then(&CloseBooks { month })
//!     .then_all(customers.map(|customer| MakeInvoice { month, customer }))
//!     .then(&TellAccounting { month });
//! let id = self.queue.start_flow(flow).await?;
//! let percent = self.queue.find_flow(&id).await?.map(|flow| flow.percent());
//! ```
//!
//! [`Flow`]: scafra_jobs::Flow
//!
//! `queue.add_with` takes a time or a priority, and `queue.cancel` stops a job.
//! A job that failed for the last time stays in the table until somebody asks
//! for it again with `queue.retry`, or removes it.

use std::{
    ops::Deref,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use scafra_core::{AsyncResource, HookFuture};
use scafra_foundation::{ShutdownPolicy, ShutdownReason};
use scafra_jobs::{
    FlowId, FlowReport, JobId, Queue, QueueLimits, QueueOptions, QueueSpec, QueueState, QueuedJob,
    QueuedReport, FLOW_TABLE, QUEUE_TABLE,
};
use serde_json::{json, Value};

use crate::{
    __private::GraphContext,
    data::{DataError, Db, Dialect},
    extension::Settlers,
    jobs::JobsSettings,
    reports::{Input, Report},
    Clock,
};

/// The jobs that wait and run. Inject it to add one.
#[derive(Clone)]
pub struct JobQueue(Queue, Arc<Mutex<Vec<&'static str>>>);

impl Deref for JobQueue {
    type Target = Queue;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

#[doc(hidden)]
pub async fn default_queue(
    context: &GraphContext,
    database: Db,
    clock: Clock,
) -> Result<JobQueue, QueueError> {
    let settings = crate::__private::load_settings::<JobsSettings>(context)?;
    let text = match database.dialect() {
        Dialect::MySql => "longtext",
        Dialect::Postgres | Dialect::Sqlite => "text",
    };
    let table = QUEUE_TABLE.replace("{text}", text);
    context
        .library_table(&database, "scafra_queue", &table)
        .await?;
    let table = FLOW_TABLE.replace("{text}", text);
    context
        .library_table(&database, "scafra_queue_flows", &table)
        .await?;
    let settings = &settings.queue;
    let queue = JobQueue(
        Queue::new(
            database,
            clock,
            QueueLimits {
                concurrency: settings.concurrency.max(1),
                retries: settings.retries,
                retry_delay: Duration::from_millis(settings.retry_delay_ms),
                poll: Duration::from_millis(settings.poll_ms.max(10)),
            },
            context.runtime(),
        ),
        Arc::default(),
    );
    let checked = queue.clone();
    context.before_start(
        "job queue",
        Box::pin(async move {
            match checked.twice().first() {
                None => Ok(()),
                Some(name) => Err(format!(
                    "two functions with `#[job]` are named `{name}`; give one of them another with `name = \"...\"`"
                )
                .into()),
            }
        }),
    );
    context.runtime().add_report(report(&queue));
    context.runtime().add_report(flows(&queue));
    if settings.enabled {
        let started = queue.clone();
        context.when_ready(
            "job queue",
            Box::pin(async move {
                started.start();
                Ok(())
            }),
        );
        if context.is_test() {
            let settled = queue.clone();
            context.runtime().change::<Settlers>(|all| {
                all.0.push(Arc::new(move || {
                    let queue = settled.clone();
                    Box::pin(async move { queue.settle().await })
                }));
            });
        }
    }
    if context.is_test() {
        // `app.shared::<JobQueue>()`
        context.runtime().share(queue.clone());
    }
    Ok(queue)
}

/// Why the queue could not be made.
#[derive(Debug, thiserror::Error)]
#[doc(hidden)]
#[non_exhaustive]
pub enum QueueError {
    #[error(transparent)]
    Settings(#[from] crate::ConfigError),
    #[error(transparent)]
    Database(#[from] DataError),
}

impl JobQueue {
    /// Adds a function with `#[job]`.
    #[doc(hidden)]
    pub fn register<J: QueuedJob>(
        &self,
        spec: QueueSpec,
        work: impl Fn(Arc<J>) -> HookFuture + Send + Sync + 'static,
    ) {
        if !self.0.handle(spec, work) {
            self.twice().push(J::NAME);
        }
    }

    fn twice(&self) -> MutexGuard<'_, Vec<&'static str>> {
        self.1.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn settle(&self) -> bool {
        let mut waited = false;
        while self.0.is_busy().await.unwrap_or(false) {
            waited = true;
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        waited
    }
}

fn describe(job: &QueuedReport) -> Value {
    let seconds = |time: std::time::SystemTime| {
        time.duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_secs())
    };
    json!({
        "id": job.id.0,
        "name": job.name,
        "state": job.state.as_str(),
        "priority": job.priority,
        "runAt": seconds(job.run_at),
        "createdAt": seconds(job.created_at),
        "attempts": job.attempts,
        "lastError": job.last_error,
    })
}

/// What is in the queue, without the work itself, which can be personal data.
fn report(queue: &JobQueue) -> Report {
    let (read, retried, cancelled) = (queue.clone(), queue.clone(), queue.clone());
    let (postponed, preferred, all) = (queue.clone(), queue.clone(), queue.clone());
    Report::new("queue", "Job queue", move || {
        let queue = read.clone();
        async move {
            let jobs = async {
                let mut jobs = queue.list(QueueState::Failed, 50).await?;
                jobs.extend(queue.list(QueueState::Running, 50).await?);
                jobs.extend(queue.list(QueueState::Waiting, 50).await?);
                Ok::<_, DataError>(jobs)
            };
            match jobs.await {
                Ok(jobs) => jobs.iter().map(describe).collect(),
                Err(_) => json!({"error": "the database did not answer"}),
            }
        }
    })
    .action("retry-failed", "Run failed jobs again", move |_| {
        let queue = all.clone();
        async move {
            let again = queue.retry_failed(None).await;
            let again = again.map_err(|error| error.to_string())?;
            Ok(json!({"again": again}))
        }
    })
    .action_with("retry", "Run now", Input::Row("id".into()), move |input| {
        let queue = retried.clone();
        async move {
            let id = id(&input)?;
            let done = queue.retry(&id).await.map_err(|error| error.to_string())?;
            Ok(json!({"id": id.0, "again": done}))
        }
    })
    .action_with(
        "postpone",
        "One hour later",
        Input::Row("id".into()),
        move |input| {
            let queue = postponed.clone();
            async move {
                let id = id(&input)?;
                let done = async {
                    let Some(job) = queue.find(&id).await? else {
                        return Ok(false);
                    };
                    let options = QueueOptions::new()
                        .at(job.run_at)
                        .delay(Duration::from_secs(3600))
                        .priority(i32::try_from(job.priority).unwrap_or_default());
                    queue.change(&id, options).await
                };
                let done = done.await.map_err(|error: DataError| error.to_string())?;
                Ok(json!({"id": id.0, "postponed": done}))
            }
        },
    )
    .action_with(
        "first",
        "Before others",
        Input::Row("id".into()),
        move |input| {
            let queue = preferred.clone();
            async move {
                let id = id(&input)?;
                let done = async {
                    let Some(job) = queue.find(&id).await? else {
                        return Ok(false);
                    };
                    let options = QueueOptions::new().at(job.run_at).priority(i32::MAX);
                    queue.change(&id, options).await
                };
                let done = done.await.map_err(|error: DataError| error.to_string())?;
                Ok(json!({"id": id.0, "first": done}))
            }
        },
    )
    .action_with("cancel", "Cancel", Input::Row("id".into()), move |input| {
        let queue = cancelled.clone();
        async move {
            let id = id(&input)?;
            let done = queue.cancel(&id).await.map_err(|error| error.to_string())?;
            Ok(json!({"id": id.0, "cancelled": done}))
        }
    })
}

fn describe_flow(flow: &FlowReport) -> Value {
    let seconds = |time: std::time::SystemTime| {
        time.duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_secs())
    };
    json!({
        "id": flow.id.0,
        "name": flow.name,
        "state": flow.state.as_str(),
        "step": format!("{} of {}", flow.step, flow.steps),
        "done": flow.done,
        "total": flow.total,
        "lastError": flow.last_error,
        "createdAt": seconds(flow.created_at),
        "endedAt": flow.ended_at.map(seconds),
    })
}

/// How far the flows are.
fn flows(queue: &JobQueue) -> Report {
    let (read, retried, cancelled) = (queue.clone(), queue.clone(), queue.clone());
    Report::new("flows", "Job flows", move || {
        let queue = read.clone();
        async move {
            match queue.flows(100).await {
                Ok(flows) => flows.iter().map(describe_flow).collect(),
                Err(_) => json!({"error": "the database did not answer"}),
            }
        }
    })
    .action_with("retry", "Go on", Input::Row("id".into()), move |input| {
        let queue = retried.clone();
        async move {
            let id = FlowId(id(&input)?.0);
            let again = queue.retry_flow(&id).await;
            let again = again.map_err(|error| error.to_string())?;
            Ok(json!({"id": id.0, "again": again}))
        }
    })
    .action_with("cancel", "Cancel", Input::Row("id".into()), move |input| {
        let queue = cancelled.clone();
        async move {
            let id = FlowId(id(&input)?.0);
            let done = queue.cancel_flow(&id).await;
            let done = done.map_err(|error| error.to_string())?;
            Ok(json!({"id": id.0, "cancelled": done}))
        }
    })
}

fn id(input: &Value) -> Result<JobId, String> {
    let id = input["id"].as_str().ok_or("write {\"id\": \"...\"}")?;
    Ok(JobId(id.to_owned()))
}

impl AsyncResource for JobQueue {
    type ShutdownError = std::convert::Infallible;

    fn request_shutdown(&self, reason: ShutdownReason) {
        self.0.request_shutdown(reason);
    }

    async fn shutdown(
        &self,
        reason: ShutdownReason,
        policy: ShutdownPolicy,
    ) -> Result<(), Self::ShutdownError> {
        self.0.shutdown(reason, policy).await
    }
}
