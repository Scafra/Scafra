//! Shared, framework-neutral foundations used by Scafra's library crates.
//!
//! This crate is intentionally small. It provides common logging, staged
//! foundation, and shutdown policy contracts; it is not an application
//! container, service locator, or event registry.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

#[cfg(feature = "clock")]
pub mod activity;
mod authorization;
mod backtrace;
#[cfg(feature = "clock")]
pub mod caller;
#[cfg(feature = "clock")]
#[doc(hidden)]
pub mod carried;
#[cfg(feature = "clock")]
pub mod clock;
pub mod correlation;
#[cfg(feature = "clock")]
pub mod current;
pub mod http_error;
mod json_log;
#[doc(hidden)]
pub use json_log::request_span;
mod logging;
#[cfg(feature = "clock")]
pub mod measure;
pub mod metrics;
pub mod problem;
pub mod report;
#[cfg(feature = "clock")]
pub mod resilience;
pub mod runtime;
mod secret;
pub mod tracecontext;

pub mod shutdown;

pub use backtrace::capture_error_backtrace;
pub use logging::{
    change_log_level, init_runtime_logging, init_runtime_logging_with_directive,
    init_runtime_logging_with_layer, init_tool_logging, log_filter, set_log_filter, BacktraceMode,
    LogFilterError, LogFormat, LogLayer, LogLevel, LoggingConfig, LoggingConfigError,
};
#[doc(hidden)]
pub use problem::rules;
pub use problem::{FieldError, FieldErrors, ProblemDetails, Validate};
pub use runtime::{AppInfo, AppRuntime, ClientAddress, PeerCertificate};
pub use scafra_plan::{phase, Network, Phase, PhaseMetadata, Rate};
pub use secret::{same_secret, Secret};
pub use shutdown::{ShutdownPolicy, ShutdownReason};

/// Re-export the standard tracing macros so all Scafra crates use the same
/// logging surface.
pub use tracing::{debug, error, info, trace, warn};

/// Emits an Scafra startup event, rendered as `STARTUP` by Scafra's default logger.
#[macro_export]
macro_rules! startup {
    ($($arg:tt)*) => {
        $crate::info!(target: "scafra::startup", $($arg)*)
    };
}

pub use authorization::{
    AuthorizationMode, AuthorizationPolicy, ControllerAuthorizationRegistration,
    RouteAuthorizationMetadata,
};
