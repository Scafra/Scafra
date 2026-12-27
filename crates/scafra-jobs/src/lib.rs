//! Scheduled jobs: cron with time zones, fixed rates and fixed delays.
//!
//! Applications write `#[scheduled]` functions and use this crate through
//! `scafra::jobs`.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod lock;
#[cfg(feature = "data")]
mod queue;
mod runner;

pub use lock::{Claim, JobLock, LockError};
#[cfg(feature = "data")]
pub use lock::{DatabaseLock, TABLE};
#[cfg(feature = "data")]
pub use queue::{
    Flow, FlowId, FlowReport, FlowState, JobId, Queue, QueueCounts, QueueLimits, QueueOptions,
    QueueSpec, QueueState, QueuedJob, QueuedReport, FLOW_TABLE, QUEUE_TABLE,
};
pub use runner::{Job, JobReport, JobSpec, Jobs, Missed, Overlap, RunError};
pub use scafra_plan::{Schedule, ScheduleError};
