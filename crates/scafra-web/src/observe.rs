//! The outermost layer of a managed application: it sees every request once.

use std::{
    future::Future,
    sync::Arc,
    time::{Instant, SystemTime},
};

use axum::{
    extract::{MatchedPath, Request},
    http::{header, HeaderMap, HeaderName, HeaderValue, Method, Version},
    response::Response,
};
use futures_util::FutureExt;
use scafra_foundation::{
    activity::{self, Activity, RequestLog},
    correlation::Correlation,
    metrics::InFlight,
    tracecontext, AppRuntime,
};
use tracing::Instrument;

/// The route of a request that no route takes.
const UNMATCHED: &str = "unmatched";

// A name that is written as text is parsed again for each request.
const REQUEST_ID: HeaderName = HeaderName::from_static("x-request-id");
const TRACE_PARENT: HeaderName = HeaderName::from_static("traceparent");
const TRACE_STATE: HeaderName = HeaderName::from_static("tracestate");
const RESOURCE_POLICY: HeaderName = HeaderName::from_static("cross-origin-resource-policy");

pub(crate) struct Observation {
    pub(crate) runtime: Arc<AppRuntime>,
    pub(crate) problem_details: bool,
    pub(crate) security_headers: bool,
    pub(crate) trusted_proxies: Arc<[crate::Network]>,
    /// For the Dev UI.
    pub(crate) requests: Option<RequestLog>,
}

pub(crate) fn observe<F: Future<Output = Response>>(
    observation: &Observation,
    mut request: Request,
    next: impl FnOnce(Request) -> F,
) -> impl Future<Output = Response> {
    let started = Instant::now();
    let active = observation.runtime.metrics().start_request();
    let mut correlation = Correlation::from_headers(
        text(request.headers(), &TRACE_PARENT),
        text(request.headers(), &REQUEST_ID),
    );
    let method = method_name(request.method());
    let matched = request.extensions().get::<MatchedPath>().cloned();
    let route = matched.as_ref().map_or(UNMATCHED, MatchedPath::as_str);
    let client = crate::client::resolve(
        request.extensions(),
        request.headers(),
        &observation.trusted_proxies,
    );
    // With the names of the OpenTelemetry semantic conventions. The path itself
    // and the address of the client are personal data, so they are not here.
    let trace = tracing::trace_span!(
        target: "scafra::trace",
        "http",
        otel.name = %format_args!("{method} {route}"),
        otel.kind = "server",
        otel.status_code = tracing::field::Empty,
        http.request.method = method,
        http.route = route,
        http.response.status_code = tracing::field::Empty,
        url.scheme = request.uri().scheme_str().unwrap_or("http"),
        network.protocol.version = protocol(request.version()),
        error.type = tracing::field::Empty,
    );
    let continued = tracecontext::continue_trace(
        &trace,
        text(request.headers(), &TRACE_PARENT),
        text(request.headers(), &TRACE_STATE),
    );
    if let Some(trace_id) = continued.map(Arc::<str>::from) {
        if correlation.request_id == correlation.trace_id {
            correlation.request_id = Arc::clone(&trace_id);
        }
        correlation.trace_id = trace_id;
    }
    // The path itself can contain personal data, so only the template is logged.
    let span = scafra_foundation::request_span(method, route, &correlation);
    let Correlation {
        trace_id,
        request_id,
    } = correlation.clone();
    let extensions = request.extensions_mut();
    extensions.insert(correlation);
    extensions.insert(scafra_foundation::ClientAddress(client.0));
    extensions.insert(Arc::clone(&observation.runtime));

    let application = Arc::clone(&observation.runtime);
    let activity = observation.requests.as_ref().map(|_| Activity::default());
    let end = End {
        runtime: Arc::clone(&observation.runtime),
        problem_details: observation.problem_details,
        security_headers: observation.security_headers,
        requests: observation.requests.clone().zip(activity.clone()),
        started,
        method,
        route: matched,
        trace_id,
        request_id,
        trace: trace.clone(),
        span: span.clone(),
        active,
    };
    let work = scafra_foundation::current::within(application, next(request))
        .instrument(span)
        .instrument(trace);
    activity::follow(activity, work).map(|response| end.finish(response))
}

/// What is left to do when a request has its answer.
struct End {
    runtime: Arc<AppRuntime>,
    problem_details: bool,
    security_headers: bool,
    requests: Option<(RequestLog, Activity)>,
    started: Instant,
    method: &'static str,
    route: Option<MatchedPath>,
    trace_id: Arc<str>,
    request_id: Arc<str>,
    trace: tracing::Span,
    span: tracing::Span,
    active: InFlight,
}

impl End {
    fn finish(self, mut response: Response) -> Response {
        let Self {
            runtime,
            method,
            trace_id,
            trace,
            span,
            active: _active,
            ..
        } = self;
        let route = self.route.as_ref().map_or(UNMATCHED, MatchedPath::as_str);
        if self.problem_details {
            response = crate::problem::rewrite(response, &trace_id);
        }
        if let Ok(value) = HeaderValue::from_str(&self.request_id) {
            response.headers_mut().insert(REQUEST_ID, value);
        }
        if self.security_headers {
            add_security_headers(response.headers_mut());
        }

        let status = response.status().as_u16();
        let elapsed = self.started.elapsed();
        runtime
            .metrics()
            .record_request(method, route, status, elapsed);
        trace.record("http.response.status_code", status);
        if status >= 500 {
            trace.record("otel.status_code", "error");
            trace.record("error.type", status);
        }
        if let Some((requests, activity)) = self.requests {
            requests.add(activity::Request {
                at: SystemTime::now(),
                method,
                route: route.to_owned(),
                status,
                duration: elapsed,
                trace_id: trace_id.to_string(),
                activity,
            });
        }
        let duration_ms = elapsed.as_secs_f64() * 1000.0;
        span.in_scope(|| {
            if status >= 500 {
                tracing::warn!(status, duration_ms, "request failed");
            } else {
                tracing::debug!(status, duration_ms, "request completed");
            }
        });
        response
    }
}

fn text<'a>(headers: &'a HeaderMap, name: &HeaderName) -> Option<&'a str> {
    headers.get(name).and_then(|value| value.to_str().ok())
}

const fn protocol(version: Version) -> &'static str {
    match version {
        Version::HTTP_10 => "1.0",
        Version::HTTP_2 => "2",
        Version::HTTP_3 => "3",
        _ => "1.1",
    }
}

/// A client can invent methods, so unknown ones share one label.
fn method_name(method: &Method) -> &'static str {
    match *method {
        Method::GET => "GET",
        Method::POST => "POST",
        Method::PUT => "PUT",
        Method::PATCH => "PATCH",
        Method::DELETE => "DELETE",
        Method::HEAD => "HEAD",
        Method::OPTIONS => "OPTIONS",
        _ => "OTHER",
    }
}

/// A header the application set itself is kept.
fn add_security_headers(headers: &mut HeaderMap) {
    headers.reserve(6);
    let is_json = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.contains("json"));
    let policy = if is_json {
        // Data is never a page, also when a browser opens it directly.
        "default-src 'none'; frame-ancestors 'none'"
    } else {
        "frame-ancestors 'none'; base-uri 'self'; object-src 'none'"
    };
    for (name, value) in [
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::X_FRAME_OPTIONS, "DENY"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::CONTENT_SECURITY_POLICY, policy),
        (RESOURCE_POLICY, "same-site"),
    ] {
        headers
            .entry(name)
            .or_insert(HeaderValue::from_static(value));
    }
}
