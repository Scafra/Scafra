//! The place where telemetry follows a request from one service to the next.
//!
//! Scafra marks its work with spans of the target [`TARGET`], which the log
//! does not show. `scafra-telemetry` turns them into traces. Without it they
//! cost one comparison.

use std::sync::OnceLock;

/// The target of the spans that describe requests, statements and jobs with
/// the names of the OpenTelemetry semantic conventions.
pub const TARGET: &str = "scafra::trace";

/// Connects spans with the `traceparent` header.
pub trait Propagation: Send + Sync {
    /// Makes the span part of the trace of the caller, or the first of a new
    /// one. Returns the id of the trace.
    fn continue_trace(
        &self,
        span: &tracing::Span,
        traceparent: Option<&str>,
        tracestate: Option<&str>,
    ) -> Option<String>;

    /// The `traceparent` for a call to another service from the current span.
    fn traceparent(&self) -> Option<String>;
}

static PROPAGATION: OnceLock<Box<dyn Propagation>> = OnceLock::new();

/// The first call wins.
pub fn set_propagation(propagation: impl Propagation + 'static) {
    let _ = PROPAGATION.set(Box::new(propagation));
}

/// See [`Propagation::continue_trace`]. `None` without telemetry.
pub fn continue_trace(
    span: &tracing::Span,
    traceparent: Option<&str>,
    tracestate: Option<&str>,
) -> Option<String> {
    PROPAGATION
        .get()?
        .continue_trace(span, traceparent, tracestate)
}

/// The `traceparent` header for a call to another service. `None` without
/// telemetry.
pub fn traceparent() -> Option<String> {
    PROPAGATION.get()?.traceparent()
}
