#![forbid(unsafe_code)]
#![warn(missing_docs)]
//! Sends logs, metrics and traces to an OpenTelemetry collector, with OTLP over
//! HTTP.
//!
//! Applications select the feature `telemetry` of `scafra` and set an address:
//!
//! ```yaml
//! telemetry:
//!   endpoint: http://localhost:4318
//! ```
//!
//! The variables `OTEL_EXPORTER_OTLP_ENDPOINT`, `OTEL_EXPORTER_OTLP_HEADERS`,
//! `OTEL_SERVICE_NAME` and `OTEL_RESOURCE_ATTRIBUTES` work too.
//!
//! Requests, statements for the database and jobs are part of a trace without
//! any code. So are your own spans from `#[tracing::instrument]`.

mod metrics;
mod sender;

use std::{collections::HashMap, sync::Arc, time::Duration};

use opentelemetry::{
    propagation::{Extractor, TextMapPropagator},
    trace::{TraceContextExt, TracerProvider},
    Context, KeyValue,
};
use opentelemetry_appender_tracing::layer::OpenTelemetryTracingBridge;
use opentelemetry_otlp::{ExporterBuildError, WithExportConfig, WithHttpConfig};
use opentelemetry_sdk::{
    logs::SdkLoggerProvider,
    propagation::TraceContextPropagator,
    trace::{Sampler, SdkTracerProvider},
    Resource,
};
use scafra_foundation::{metrics::Metrics, tracecontext, LogLayer};
use tracing::level_filters::LevelFilter;
use tracing_opentelemetry::OpenTelemetrySpanExt;
use tracing_subscriber::{
    filter::{filter_fn, Targets},
    Layer, Registry,
};

use crate::sender::Sender;

/// What is sent, and to whom.
#[derive(Clone)]
pub struct Options {
    /// The address of the collector, such as `http://localhost:4318`.
    pub endpoint: String,
    /// For every request to the collector, such as a key. They are secrets and
    /// not part of the `Debug` output.
    pub headers: Vec<(String, String)>,
    /// What the collector calls the application.
    pub service_name: String,
    /// The version of the application.
    pub service_version: String,
    /// Such as `deployment.environment.name`.
    pub attributes: Vec<(String, String)>,
    /// Whether traces are sent.
    pub traces: bool,
    /// Whether metrics are sent.
    pub metrics: bool,
    /// Whether logs are sent.
    pub logs: bool,
    /// The part of the traces that begin here and are kept, from 0 to 1. The
    /// choice of the caller goes first.
    pub sample_ratio: f64,
    /// The time between two reports of the metrics.
    pub metrics_interval: Duration,
}

impl std::fmt::Debug for Options {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Options")
            .field("endpoint", &self.endpoint)
            .field("headers", &self.headers.len())
            .field("service_name", &self.service_name)
            .field("traces", &self.traces)
            .field("metrics", &self.metrics)
            .field("logs", &self.logs)
            .finish_non_exhaustive()
    }
}

/// Why telemetry could not be started.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum TelemetryError {
    /// The address of the collector is not valid.
    #[error("the address of the collector must look like `http://localhost:4318`")]
    Endpoint,

    /// A header is not written as `name=value`.
    #[error("a header for the collector has a name or a value that HTTP does not allow")]
    Header,

    /// The part that sends could not be made.
    #[error("telemetry could not be prepared")]
    Exporter(#[from] ExporterBuildError),

    /// The connection could not be made.
    #[error("the HTTP client of the telemetry could not be made")]
    Client(#[source] reqwest::Error),
}

/// Sends telemetry until it is stopped.
pub struct Telemetry {
    traces: Option<SdkTracerProvider>,
    logs: Option<SdkLoggerProvider>,
    metrics: Option<tokio::task::JoinHandle<()>>,
    last_metrics: Option<Arc<metrics::Reporter>>,
}

impl Telemetry {
    /// Must run on a Tokio runtime. Give the layer to
    /// [`init_runtime_logging_with_layer`](scafra_foundation::init_runtime_logging_with_layer).
    pub fn start(
        options: &Options,
        measurements: Arc<Metrics>,
    ) -> Result<(Self, Option<LogLayer>), TelemetryError> {
        let endpoint = options.endpoint.trim_end_matches('/');
        let valid = endpoint
            .parse::<http::Uri>()
            .is_ok_and(|uri| matches!(uri.scheme_str(), Some("http" | "https")));
        if !valid {
            return Err(TelemetryError::Endpoint);
        }
        for (name, value) in &options.headers {
            if name.parse::<http::HeaderName>().is_err()
                || value.parse::<http::HeaderValue>().is_err()
            {
                return Err(TelemetryError::Header);
            }
        }
        let sender = Sender::new().map_err(TelemetryError::Client)?;
        let headers = options.headers.iter().cloned().collect::<HashMap<_, _>>();
        let resource = resource(options);
        let mut telemetry = Self {
            traces: None,
            logs: None,
            metrics: None,
            last_metrics: None,
        };
        let mut layers: Vec<LogLayer> = Vec::new();
        if options.traces {
            let exporter = opentelemetry_otlp::SpanExporter::builder()
                .with_http()
                .with_http_client(sender.clone())
                .with_endpoint(format!("{endpoint}/v1/traces"))
                .with_headers(headers.clone())
                .build()?;
            let provider = SdkTracerProvider::builder()
                .with_batch_exporter(exporter)
                .with_sampler(Sampler::ParentBased(Box::new(Sampler::TraceIdRatioBased(
                    options.sample_ratio,
                ))))
                .with_resource(resource.clone())
                .build();
            let wanted = Targets::new()
                .with_default(LevelFilter::INFO)
                .with_target(tracecontext::TARGET, LevelFilter::TRACE)
                // These only connect log lines, and tell the same story.
                .with_target("scafra_web::observe", LevelFilter::OFF)
                .with_target("scafra_jobs::runner", LevelFilter::OFF)
                .with_target("opentelemetry", LevelFilter::OFF);
            layers.push(
                tracing_opentelemetry::layer::<Registry>()
                    .with_tracer(provider.tracer("scafra"))
                    .with_location(false)
                    .with_threads(false)
                    .with_target(false)
                    .with_tracked_inactivity(false)
                    // Log lines are sent as logs, with the id of the trace.
                    .with_filter(filter_fn(|metadata| metadata.is_span()))
                    .with_filter(wanted)
                    .boxed(),
            );
            telemetry.traces = Some(provider);
            tracecontext::set_propagation(W3c(TraceContextPropagator::new()));
        }
        if options.logs {
            let exporter = opentelemetry_otlp::LogExporter::builder()
                .with_http()
                .with_http_client(sender.clone())
                .with_endpoint(format!("{endpoint}/v1/logs"))
                .with_headers(headers.clone())
                .build()?;
            let provider = SdkLoggerProvider::builder()
                .with_batch_exporter(exporter)
                .with_resource(resource)
                .build();
            // What the sender itself writes would go round in circles.
            let wanted = Targets::new()
                .with_default(LevelFilter::INFO)
                .with_target("opentelemetry", LevelFilter::OFF)
                .with_target("hyper", LevelFilter::OFF)
                .with_target("reqwest", LevelFilter::OFF)
                .with_target("h2", LevelFilter::OFF);
            layers.push(
                OpenTelemetryTracingBridge::new(&provider)
                    .with_filter(wanted)
                    .boxed(),
            );
            telemetry.logs = Some(provider);
        }
        if options.metrics {
            let reporter = Arc::new(metrics::Reporter::new(
                format!("{endpoint}/v1/metrics"),
                headers,
                sender,
                measurements,
                attributes(options),
            ));
            let working = Arc::clone(&reporter);
            let interval = options.metrics_interval.max(Duration::from_secs(1));
            telemetry.metrics = Some(tokio::spawn(async move {
                loop {
                    tokio::time::sleep(interval).await;
                    working.report().await;
                }
            }));
            telemetry.last_metrics = Some(reporter);
        }
        let layer = (!layers.is_empty()).then(|| layers.boxed());
        Ok((telemetry, layer))
    }

    /// Sends what is left. Call it when everything else has stopped.
    pub async fn stop(mut self, patience: Duration) {
        if let Some(task) = self.metrics.take() {
            task.abort();
        }
        let metrics = async {
            if let Some(reporter) = &self.last_metrics {
                reporter.report().await;
            }
        };
        let _ = tokio::time::timeout(patience, metrics).await;
        let (traces, logs) = (self.traces.take(), self.logs.take());
        // Both wait for a thread of their own.
        let _ = tokio::task::spawn_blocking(move || {
            if let Some(traces) = traces {
                let _ = traces.shutdown_with_timeout(patience);
            }
            if let Some(logs) = logs {
                let _ = logs.shutdown_with_timeout(patience);
            }
        })
        .await;
    }
}

impl Drop for Telemetry {
    fn drop(&mut self) {
        if let Some(task) = &self.metrics {
            task.abort();
        }
    }
}

fn attributes(options: &Options) -> Vec<(String, String)> {
    let mut attributes = vec![
        ("service.name".to_owned(), options.service_name.clone()),
        (
            "service.version".to_owned(),
            options.service_version.clone(),
        ),
        ("service.instance.id".to_owned(), instance_id().to_owned()),
        ("telemetry.sdk.language".to_owned(), "rust".to_owned()),
        ("telemetry.sdk.name".to_owned(), "opentelemetry".to_owned()),
    ];
    for (name, value) in &options.attributes {
        match attributes.iter_mut().find(|(other, _)| other == name) {
            Some((_, other)) => other.clone_from(value),
            None => attributes.push((name.clone(), value.clone())),
        }
    }
    attributes
}

/// Two instances of one service must not write to the same series.
fn instance_id() -> &'static str {
    static ID: std::sync::OnceLock<Arc<str>> = std::sync::OnceLock::new();
    ID.get_or_init(scafra_foundation::correlation::random_id)
}

fn resource(options: &Options) -> Resource {
    Resource::builder_empty()
        .with_attributes(
            attributes(options)
                .into_iter()
                .map(|(name, value)| KeyValue::new(name, value)),
        )
        .build()
}

struct W3c(TraceContextPropagator);

struct Headers<'a>(Option<&'a str>, Option<&'a str>);

impl Extractor for Headers<'_> {
    fn get(&self, key: &str) -> Option<&str> {
        match key {
            "traceparent" => self.0,
            "tracestate" => self.1,
            _ => None,
        }
    }

    fn keys(&self) -> Vec<&str> {
        vec!["traceparent", "tracestate"]
    }
}

impl tracecontext::Propagation for W3c {
    fn continue_trace(
        &self,
        span: &tracing::Span,
        traceparent: Option<&str>,
        tracestate: Option<&str>,
    ) -> Option<String> {
        if span.is_disabled() {
            return None;
        }
        if traceparent.is_some() {
            let parent = self
                .0
                .extract_with_context(&Context::new(), &Headers(traceparent, tracestate));
            if parent.span().span_context().is_valid() {
                let _ = span.set_parent(parent);
            }
        }
        let context = span.context();
        let span = context.span();
        let id = span.span_context();
        id.is_valid().then(|| id.trace_id().to_string())
    }

    fn traceparent(&self) -> Option<String> {
        let context = tracing::Span::current().context();
        let span = context.span();
        let id = span.span_context();
        id.is_valid().then(|| {
            format!(
                "00-{}-{}-{:02x}",
                id.trace_id(),
                id.span_id(),
                id.trace_flags().to_u8()
            )
        })
    }
}
