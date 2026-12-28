pub use crate::context::{load_live, load_settings, GraphContext};
#[cfg(feature = "web")]
pub use crate::launch::launch;
#[cfg(feature = "worker")]
pub use crate::launch::{launch_worker, Kind};
pub use crate::program::{Program, Route};
pub use inventory;
pub use regex;
pub use scafra_foundation as foundation;
pub use serde;
#[cfg(any(feature = "worker", feature = "scheduler"))]
pub use tokio;
pub use tracing;

/// Calls the newest code of a function. The answer is in a box, because the new
/// code can need more space than the old one.
#[cfg(feature = "hotpatch")]
pub fn replaceable<A, T, F>(
    values: A,
    call: F,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send>>
where
    F: FnMut(A) -> std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send>>,
{
    dioxus_devtools::subsecond::HotFn::current(call).call((values,))
}

/// The components that a test takes as arguments, by type and qualifier.
#[derive(Default)]
pub struct Wanted(Vec<std::any::TypeId>);

impl Wanted {
    pub fn add<T: 'static, Q: 'static>(&mut self) {
        self.0.push(std::any::TypeId::of::<Offer<T, Q>>());
    }

    pub fn contains<T: 'static, Q: 'static>(&self) -> bool {
        self.0.contains(&std::any::TypeId::of::<Offer<T, Q>>())
    }
}

/// `Q` is the qualifier, or `()`.
struct Offer<T, Q>(T, std::marker::PhantomData<fn() -> Q>);

impl<T: Clone, Q> Clone for Offer<T, Q> {
    fn clone(&self) -> Self {
        Self(self.0.clone(), std::marker::PhantomData)
    }
}

/// The graph of a test leaves here what the test wants.
pub fn offer<T: Clone + Send + Sync + 'static, Q: 'static>(context: &GraphContext, value: T) {
    let offer: Offer<T, Q> = Offer(value, std::marker::PhantomData);
    context.runtime().share(Some(offer));
}

/// The value belongs to the test from here on, so that the application is not
/// kept in memory after it.
#[cfg(feature = "test")]
pub(crate) fn take<T: Clone + Send + Sync + 'static, Q: 'static>(
    context: &GraphContext,
) -> Option<T> {
    let offer = context.runtime().get::<Option<Offer<T, Q>>>().flatten()?;
    context.runtime().share(None::<Offer<T, Q>>);
    Some(offer.0)
}

/// A constructed application that is not serving yet.
#[cfg(feature = "web")]
pub struct Booted<R> {
    pub router: crate::web::FinalizedRouter,
    pub hooks: scafra_core::LifecycleHooks,
    pub resources: R,
}

/// Closes resources again when the routes cannot be put together.
#[cfg(feature = "web")]
pub async fn finish_boot<R: scafra_core::AsyncResourceSet>(
    router: Result<crate::web::FinalizedRouter, crate::WebError>,
    hooks: scafra_core::LifecycleHooks,
    resources: R,
    policy: crate::ShutdownPolicy,
) -> Result<Booted<R>, crate::StartupError> {
    match router {
        Ok(router) => Ok(Booted {
            router,
            hooks,
            resources,
        }),
        Err(error) => {
            if let Err(cleanup) = resources
                .shutdown(crate::ShutdownReason::StartupFailure, policy)
                .await
            {
                log_cleanup_failure(&crate::StartupError::from(cleanup));
            }
            Err(error.into())
        }
    }
}

/// What is behind an error, one line for each. It can hold secrets.
#[allow(dead_code)]
pub(crate) fn causes(error: &dyn std::error::Error) -> String {
    let mut text = String::new();
    let mut last = error.to_string();
    let mut next = error.source();
    while let Some(cause) = next {
        let cause_text = cause.to_string();
        if cause_text != last {
            text.push_str("\n  because: ");
            text.push_str(&cause_text);
        }
        last = cause_text;
        next = cause.source();
    }
    text
}

#[cfg(feature = "worker")]
use crate::launch::runs_without_server;

/// Only `launch_worker` runs a program without a server.
#[cfg(not(feature = "worker"))]
fn runs_without_server() -> bool {
    false
}

/// Whether the text of a startup error is printed, which can hold secrets.
/// Never in a release build. In a debug build, the terminal of the developer
/// is no log: a web program shows it when `scafra dev` or `cargo run` watches
/// it, and a worker or cli program always, because a person started it there
/// and `cargo run` does not always watch it.
fn shows_reason(debug_build: bool, watched: bool, without_server: bool) -> bool {
    debug_build && (watched || without_server)
}

/// Logs a bounded startup failure for the generated application entry point.
///
/// This intentionally does not format the error, except in a debug build as
/// `shows_reason` says: startup payloads can contain application-provided
/// messages or secret-bearing configuration.
pub fn log_startup_failure(error: &crate::StartupError) {
    // Configuration can fail before the tracing subscriber is initialized.
    // Only fixed hints are printed: arbitrary error payloads may hold secrets.
    eprintln!(
        "Scafra application_startup_failed ({}). `scafra explain {}` tells more",
        error.kind(),
        error.code()
    );
    if shows_reason(
        cfg!(debug_assertions),
        std::env::var_os("SCAFRA_DEV_CHILD").is_some(),
        runs_without_server(),
    ) {
        eprintln!("{error}{}", causes(error));
    }
    if let crate::StartupError::Config(config) = error {
        let namespace = match config {
            crate::ConfigError::InvalidValue { path, .. } => [
                "security",
                "actuator",
                "scheduler",
                "bootui",
                "server",
                "logging",
                "startup",
            ]
            .into_iter()
            .find(|name| path == name || path.starts_with(&format!("{name}."))),
            _ => None,
        };
        if let Some(namespace) = namespace {
            eprintln!("Scafra `{namespace}` configuration rejected: a module is unavailable or a field is unknown; check its Cargo feature and configuration keys");
        } else {
            eprintln!("Scafra configuration rejected; check selected sources, Cargo features, value types and required credentials");
        }
    }
    match error {
        crate::StartupError::Graph(scafra_core::GraphError::ProviderFailure(failure)) => {
            log_resource_cleanup_failures(failure.cleanup_failures());
            foundation::error!(
                error_kind = error.kind(),
                provider = failure.provider(),
                operation = failure.operation(),
                cleanup_failure_count = failure.cleanup_failures().len(),
                "application_startup_failed"
            );
        }
        #[cfg(feature = "web")]
        crate::StartupError::Web(scafra_web::WebError::Bind { address, source }) => {
            foundation::error!(
                error_kind = error.kind(),
                web_error_kind = "bind",
                %address,
                source = %source,
                "application_startup_failed"
            );
        }
        #[cfg(feature = "web")]
        crate::StartupError::Web(scafra_web::WebError::DuplicateRoute { method, path, .. }) => {
            foundation::error!(
                error_kind = error.kind(),
                web_error_kind = "duplicate_route",
                %method,
                %path,
                "application_startup_failed"
            );
        }
        #[cfg(feature = "web")]
        crate::StartupError::Web(scafra_web::WebError::Server(source)) => {
            foundation::error!(
                error_kind = error.kind(),
                web_error_kind = "server",
                source = %source,
                "application_startup_failed"
            );
        }
        _ => foundation::error!(error_kind = error.kind(), "application_startup_failed"),
    }
}

/// Logs cleanup failure metadata without formatting application-provided
/// lifecycle messages.
pub fn log_cleanup_failure(error: &crate::StartupError) {
    let failure_count = match error {
        crate::StartupError::Core(error) => {
            let failures = error.lifecycle_cleanup_failures();
            for failure in failures {
                let participant = failure.participant();
                foundation::error!(
                    participant = participant.name(),
                    source = participant.source(),
                    phase = failure.phase().name(),
                    "application_lifecycle_cleanup_failed"
                );
            }
            failures.len()
        }
        crate::StartupError::Graph(error) => {
            let failures = error.cleanup_failures();
            log_resource_cleanup_failures(failures);
            failures.len()
        }
        _ => 0,
    };
    foundation::error!(
        error_kind = "lifecycle_cleanup",
        failure_count,
        "application_cleanup_failed"
    );
}

fn log_resource_cleanup_failures(failures: &[scafra_core::ProviderFailure]) {
    for failure in failures {
        foundation::error!(
            provider = failure.provider(),
            operation = failure.operation(),
            source = failure.source_location(),
            "application_resource_cleanup_failed"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::shows_reason;

    #[test]
    fn the_reason_of_a_startup_failure_is_shown_in_debug_builds_only() {
        // A worker or cli program in a debug build, watched or not.
        assert!(shows_reason(true, false, true));
        assert!(shows_reason(true, true, true));
        // A web program only when `scafra dev` or `cargo run` watches it.
        assert!(shows_reason(true, true, false));
        assert!(!shows_reason(true, false, false));
        // Never in a release build: the text can hold secrets.
        for watched in [false, true] {
            for without_server in [false, true] {
                assert!(!shows_reason(false, watched, without_server));
            }
        }
    }
}
