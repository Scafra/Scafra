//! The few types that both an application and the macros need.
//!
//! The macros and the build script run on the computer that compiles. If they
//! used `scafra-core`, Tokio and the logging would be compiled twice.
//! Applications find these types in `scafra`, `scafra-core`,
//! `scafra-foundation` and `scafra-jobs`.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod kind;
mod limits;
pub mod phase;
#[cfg(feature = "schedule")]
mod schedule;

pub use kind::GraphNodeKind;
pub use limits::{Network, Rate};
pub use phase::{Phase, PhaseMetadata};
#[cfg(feature = "schedule")]
pub use schedule::{Schedule, ScheduleError};
