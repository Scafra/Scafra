//! Background work that belongs to the application.
//!
//! ```ignore
//! #[on_start]
//! async fn start(tasks: Arc<Tasks>, queue: Arc<Queue>) {
//!     tasks.supervise("mail queue", Restart::on_failure(), move || {
//!         let queue = Arc::clone(&queue);
//!         async move { queue.deliver().await }
//!     });
//! }
//! ```
//!
//! A panic is logged with the name of the task and never ends the process.

use std::{
    convert::Infallible,
    future::Future,
    sync::{Arc, Mutex, PoisonError, Weak},
    time::{Duration, Instant},
};

use scafra_core::{__private::HookOutput, AsyncResource};
use scafra_foundation::{AppRuntime, ShutdownPolicy, ShutdownReason};
use tokio::{
    sync::watch,
    task::{JoinError, JoinSet},
};

/// What happens when a supervised task ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Restart {
    always: bool,
    failures: bool,
    max_restarts: Option<u32>,
    first_delay: Duration,
    longest_delay: Duration,
}

impl Restart {
    const DEFAULT: Self = Self {
        always: false,
        failures: true,
        max_restarts: None,
        first_delay: Duration::from_millis(200),
        longest_delay: Duration::from_secs(30),
    };

    /// The task runs once.
    pub const fn never() -> Self {
        Self {
            failures: false,
            ..Self::DEFAULT
        }
    }

    /// Starts again after an error or a panic.
    pub const fn on_failure() -> Self {
        Self::DEFAULT
    }

    /// Starts again whenever it ends.
    pub const fn always() -> Self {
        Self {
            always: true,
            ..Self::DEFAULT
        }
    }

    /// Gives up after this many restarts in a row.
    pub const fn at_most(mut self, restarts: u32) -> Self {
        self.max_restarts = Some(restarts);
        self
    }

    /// The wait before the first restart, which doubles up to `longest`. It
    /// starts over when a task has run for longer than that.
    pub const fn with_delay(mut self, first: Duration, longest: Duration) -> Self {
        self.first_delay = first;
        self.longest_delay = longest;
        self
    }

    fn delay(&self, restarts: u32) -> Duration {
        let factor = 2_u32.saturating_pow(restarts.min(20));
        self.first_delay
            .saturating_mul(factor)
            .min(self.longest_delay)
    }
}

/// What a task does now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskState {
    /// It works.
    Running,
    /// Waiting before the next start.
    Restarting,
    /// It ended without an error.
    Finished,
    /// Failed and not started again.
    Failed,
    /// Ended because the application stops.
    Stopped,
}

/// A task as the Dev UI and `/actuator` show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskStatus {
    /// The name that it was started with.
    pub name: String,
    /// What it does now.
    pub state: TaskState,
    /// How often it was started again.
    pub restarts: u32,
    /// Why it was started again the last time.
    pub last_error: Option<String>,
}

/// The background tasks of the application. Inject it as `Arc<Tasks>`.
#[derive(Clone)]
pub struct Tasks(Arc<Inner>);

struct Inner {
    running: Mutex<JoinSet<()>>,
    status: Mutex<Vec<TaskStatus>>,
    stopping: watch::Sender<bool>,
    /// The application holds the tasks, so they must not hold it.
    application: Weak<AppRuntime>,
    /// Tasks of [`Tasks::spawn`] that have not ended.
    unfinished: watch::Sender<usize>,
}

/// Counts one task until it is dropped, also when the application stops.
struct Unfinished(Tasks);

impl Drop for Unfinished {
    fn drop(&mut self) {
        self.0 .0.unfinished.send_modify(|count| *count -= 1);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Finished tasks that are remembered for the report.
const REMEMBERED: usize = 200;

impl Default for Tasks {
    fn default() -> Self {
        Self::of(Weak::new())
    }
}

impl Tasks {
    fn of(application: Weak<AppRuntime>) -> Self {
        Self(Arc::new(Inner {
            application,
            running: Mutex::new(JoinSet::new()),
            status: Mutex::default(),
            stopping: watch::Sender::new(false),
            unfinished: watch::Sender::new(0),
        }))
    }
}

impl Tasks {
    /// Runs `future` once. When the application stops, it is allowed to finish
    /// within the grace period. `false` means that the application has already
    /// begun to stop, and the task did not start.
    pub fn spawn<F>(&self, name: impl Into<String>, future: F) -> bool
    where
        F: Future + Send + 'static,
        F::Output: HookOutput,
    {
        let name = name.into();
        let tasks = self.clone();
        let status = self.track(&name);
        self.0.unfinished.send_modify(|count| *count += 1);
        let unfinished = Unfinished(self.clone());
        self.start(async move {
            let _unfinished = unfinished;
            let within = tasks.clone();
            let error = outcome(tokio::spawn(async move {
                within
                    .within(future)
                    .await
                    .into_hook_result()
                    .map_err(|error| error.to_string())
            }))
            .await;
            if let Some(error) = &error {
                tracing::error!(task = %name, %error, "background task failed");
            }
            let state = if error.is_some() {
                TaskState::Failed
            } else {
                TaskState::Finished
            };
            tasks.update(status, state, 0, error);
        })
    }

    /// Runs `work` and starts it again as `restart` says. When the application
    /// stops, the task is dropped at its next `await`.
    pub fn supervise<W, F>(&self, name: impl Into<String>, restart: Restart, work: W) -> bool
    where
        W: Fn() -> F + Send + 'static,
        F: Future + Send + 'static,
        F::Output: HookOutput,
    {
        let name = name.into();
        let tasks = self.clone();
        let status = self.track(&name);
        let mut stopping = self.0.stopping.subscribe();
        self.start(async move {
            let mut restarts = 0;
            // Only failures without a long run between them count.
            let mut in_a_row = 0;
            loop {
                let started = Instant::now();
                let future = work();
                let within = tasks.clone();
                let mut task = AbortOnDrop(tokio::spawn(async move {
                    within.within(future).await.into_hook_result().map_err(|error| error.to_string())
                }));
                let error = tokio::select! {
                    error = outcome(&mut task.0) => error,
                    _ = stopping.wait_for(|stopping| *stopping) => {
                        tasks.update(status, TaskState::Stopped, restarts, None);
                        return;
                    }
                };
                if started.elapsed() > restart.longest_delay {
                    in_a_row = 0;
                }
                let again = restart.always || (restart.failures && error.is_some());
                let allowed = restart.max_restarts.is_none_or(|most| in_a_row < most);
                match &error {
                    Some(error) if again && allowed => {
                        tracing::error!(task = %name, %error, restarts, "background task failed and starts again");
                    }
                    Some(error) => {
                        tracing::error!(task = %name, %error, restarts, "background task failed and does not start again");
                    }
                    None => {}
                }
                if !again || !allowed {
                    let state = if error.is_some() {
                        TaskState::Failed
                    } else {
                        TaskState::Finished
                    };
                    tasks.update(status, state, restarts, error);
                    return;
                }
                tasks.update(status, TaskState::Restarting, restarts, error);
                tokio::select! {
                    () = tokio::time::sleep(restart.delay(in_a_row)) => {}
                    _ = stopping.wait_for(|stopping| *stopping) => {
                        tasks.update(status, TaskState::Stopped, restarts, None);
                        return;
                    }
                }
                restarts += 1;
                in_a_row += 1;
                tasks.update(status, TaskState::Running, restarts, None);
            }
        })
    }

    /// Every task with its state, the oldest first.
    pub fn report(&self) -> Vec<TaskStatus> {
        lock(&self.0.status).clone()
    }

    /// Resolves when the application begins to stop.
    pub async fn stopping(&self) {
        let mut stopping = self.0.stopping.subscribe();
        // The sender lives as long as `self`.
        let _ = stopping.wait_for(|stopping| *stopping).await;
    }

    /// Waits for the tasks that were started with [`Tasks::spawn`].
    #[cfg(feature = "test")]
    pub(crate) async fn settled(&self) {
        let mut unfinished = self.0.unfinished.subscribe();
        let _ = unfinished.wait_for(|count| *count == 0).await;
    }

    /// Lets the work know which application it belongs to.
    async fn within<F: Future>(&self, work: F) -> F::Output {
        match self.0.application.upgrade() {
            Some(application) => scafra_foundation::current::within(application, work).await,
            None => work.await,
        }
    }

    fn start(&self, supervisor: impl Future<Output = ()> + Send + 'static) -> bool {
        let mut running = lock(&self.0.running);
        if *self.0.stopping.borrow() {
            return false;
        }
        while running.try_join_next().is_some() {}
        running.spawn(supervisor);
        true
    }

    fn track(&self, name: &str) -> TaskId {
        let mut status = lock(&self.0.status);
        if status.len() >= REMEMBERED {
            // Identities are positions, so finished entries are reused.
            let free = status
                .iter()
                .position(|entry| matches!(entry.state, TaskState::Finished | TaskState::Stopped));
            if let Some(index) = free {
                status[index] = new_status(name);
                return TaskId(index);
            }
        }
        status.push(new_status(name));
        TaskId(status.len() - 1)
    }

    fn update(&self, id: TaskId, state: TaskState, restarts: u32, error: Option<String>) {
        if let Some(entry) = lock(&self.0.status).get_mut(id.0) {
            entry.state = state;
            entry.restarts = restarts;
            if error.is_some() {
                entry.last_error = error;
            }
        }
    }
}

#[derive(Clone, Copy)]
struct TaskId(usize);

fn new_status(name: &str) -> TaskStatus {
    TaskStatus {
        name: name.to_owned(),
        state: TaskState::Running,
        restarts: 0,
        last_error: None,
    }
}

struct AbortOnDrop<T>(tokio::task::JoinHandle<T>);

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// The error of a task, also when it panicked.
async fn outcome(
    task: impl Future<Output = Result<Result<(), String>, JoinError>>,
) -> Option<String> {
    match task.await {
        Ok(result) => result.err(),
        Err(error) => Some(match error.try_into_panic() {
            Ok(panic) => {
                let text = panic
                    .downcast_ref::<&str>()
                    .map(|text| (*text).to_owned())
                    .or_else(|| panic.downcast_ref::<String>().cloned())
                    .unwrap_or_else(|| "no message".to_owned());
                format!("panicked: {text}")
            }
            Err(_) => "was cancelled".to_owned(),
        }),
    }
}

impl AsyncResource for Tasks {
    type ShutdownError = Infallible;

    fn request_shutdown(&self, _reason: ShutdownReason) {
        let _running = lock(&self.0.running);
        self.0.stopping.send_replace(true);
    }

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
                .filter(|task| task.state == TaskState::Running)
                .map(|task| task.name)
                .collect::<Vec<_>>();
            tracing::warn!(tasks = ?names, "background tasks did not finish in time");
            running.shutdown().await;
        }
        Ok(())
    }
}

#[doc(hidden)]
pub async fn default_tasks(context: &crate::__private::GraphContext) -> Tasks {
    let tasks = Tasks::of(Arc::downgrade(context.runtime()));
    context.runtime().share(tasks.clone());
    tasks
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    const QUICK: Restart =
        Restart::on_failure().with_delay(Duration::from_millis(1), Duration::from_millis(5));

    async fn wait_for(tasks: &Tasks, state: TaskState) -> TaskStatus {
        for _ in 0..500 {
            if let Some(task) = tasks.report().into_iter().find(|task| task.state == state) {
                return task;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        panic!("no task is {state:?}: {:?}", tasks.report());
    }

    #[tokio::test]
    async fn a_panic_is_recorded_and_the_task_starts_again() {
        let tasks = Tasks::default();
        let runs = Arc::new(AtomicU32::new(0));
        let counter = Arc::clone(&runs);
        tasks.supervise("importer", QUICK, move || {
            let run = counter.fetch_add(1, Ordering::SeqCst);
            async move {
                assert!(run >= 2, "run {run} is broken");
            }
        });
        let task = wait_for(&tasks, TaskState::Finished).await;
        assert_eq!((task.restarts, runs.load(Ordering::SeqCst)), (2, 3));
        assert_eq!(
            task.last_error.as_deref(),
            Some("panicked: run 1 is broken")
        );
    }

    #[tokio::test]
    async fn the_policy_decides_when_to_give_up() {
        let tasks = Tasks::default();
        tasks.supervise("broken", QUICK.at_most(3), || async {
            Err::<(), _>(std::io::Error::other("no disk"))
        });
        let task = wait_for(&tasks, TaskState::Failed).await;
        assert_eq!(task.restarts, 3);
        assert_eq!(task.last_error.as_deref(), Some("no disk"));

        let tasks = Tasks::default();
        tasks.supervise("once", Restart::never(), || async {
            Err::<(), _>(std::io::Error::other("no disk"))
        });
        assert_eq!(wait_for(&tasks, TaskState::Failed).await.restarts, 0);
    }

    #[tokio::test]
    async fn stopping_ends_loops_and_lets_single_tasks_finish() {
        let tasks = Tasks::default();
        tasks.supervise("loop", Restart::always(), || async {
            tokio::time::sleep(Duration::from_secs(3600)).await;
        });
        let done = Arc::new(AtomicU32::new(0));
        let counter = Arc::clone(&done);
        tasks.spawn("mail", async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            counter.store(1, Ordering::SeqCst);
        });
        let started = Instant::now();
        let Ok(()) = tasks
            .shutdown(ShutdownReason::Signal, ShutdownPolicy::default())
            .await;
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(done.load(Ordering::SeqCst), 1);
        assert_eq!(tasks.report()[0].state, TaskState::Stopped);
        assert!(!tasks.spawn("late", async {}));
    }
}
