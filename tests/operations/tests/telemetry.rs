//! A collector receives what the application sends, without code for it.
#![cfg(unix)]

mod process;

use std::sync::{Arc, Mutex};

use axum::{body::Bytes, extract::State, http::HeaderMap, routing::post, Router};
use opentelemetry_proto::tonic::{
    collector::{
        logs::v1::ExportLogsServiceRequest, metrics::v1::ExportMetricsServiceRequest,
        trace::v1::ExportTraceServiceRequest,
    },
    common::v1::{any_value::Value, KeyValue},
    trace::v1::Span,
};
use prost::Message;

#[derive(Default)]
struct Received {
    traces: Vec<ExportTraceServiceRequest>,
    logs: Vec<ExportLogsServiceRequest>,
    metrics: Vec<ExportMetricsServiceRequest>,
    keys: Vec<String>,
}

type Shared = Arc<Mutex<Received>>;

async fn collect<T: Message + Default>(
    received: &Shared,
    headers: &HeaderMap,
    body: &Bytes,
    keep: impl FnOnce(&mut Received, T),
) {
    let message = T::decode(body.clone()).expect("a message of OTLP");
    let mut received = received.lock().unwrap();
    let key = headers.get("x-key").expect("the header from the settings");
    received.keys.push(key.to_str().unwrap().to_owned());
    keep(&mut received, message);
}

async fn collector() -> (String, Shared) {
    let received = Shared::default();
    let router = Router::new()
        .route(
            "/v1/traces",
            post(
                |State(all): State<Shared>, headers: HeaderMap, body: Bytes| async move {
                    collect(&all, &headers, &body, |all, message| {
                        all.traces.push(message)
                    })
                    .await;
                },
            ),
        )
        .route(
            "/v1/logs",
            post(
                |State(all): State<Shared>, headers: HeaderMap, body: Bytes| async move {
                    collect(&all, &headers, &body, |all, message| all.logs.push(message)).await;
                },
            ),
        )
        .route(
            "/v1/metrics",
            post(
                |State(all): State<Shared>, headers: HeaderMap, body: Bytes| async move {
                    collect(&all, &headers, &body, |all, message| {
                        all.metrics.push(message)
                    })
                    .await;
                },
            ),
        )
        .with_state(Arc::clone(&received));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await });
    (address, received)
}

fn value(attributes: &[KeyValue], name: &str) -> Option<String> {
    let value = attributes.iter().find(|attribute| attribute.key == name)?;
    match value.value.as_ref()?.value.as_ref()? {
        Value::StringValue(text) => Some(text.clone()),
        Value::IntValue(number) => Some(number.to_string()),
        other => Some(format!("{other:?}")),
    }
}

const TRACE: &str = "4bf92f3577b34da6a3ce929d0e0e4736";

#[tokio::test(flavor = "multi_thread")]
async fn a_collector_gets_logs_metrics_and_traces() {
    let (address, received) = collector().await;
    let application = process::Application::start(&[
        ("SCAFRA_TELEMETRY_ENDPOINT", &address),
        (
            "OTEL_EXPORTER_OTLP_HEADERS",
            "x-key=a-key-for-the-collector",
        ),
        (
            "OTEL_RESOURCE_ATTRIBUTES",
            "deployment.environment.name=test",
        ),
        // Traces do not depend on what the log shows.
        ("SCAFRA_LOGGING_LEVEL", "warn"),
    ])
    .await;
    let client = reqwest::Client::new();
    let answer = client
        .get(application.url("/notes"))
        .header("traceparent", format!("00-{TRACE}-00f067aa0ba902b7-01"))
        .send()
        .await
        .unwrap();
    assert_eq!(answer.status(), 200);
    let failed = client.get(application.url("/broken")).send().await.unwrap();
    assert_eq!(failed.status(), 500);
    let problem = failed.json::<serde_json::Value>().await.unwrap();
    let counted = client.post(application.url("/count")).send().await.unwrap();
    assert_eq!(counted.status(), 204);
    let far = client.get(application.url("/far")).send().await.unwrap();
    assert_eq!(far.status(), 200);
    // The outbox, the message and the job take a moment.
    tokio::time::sleep(std::time::Duration::from_millis(700)).await;
    // The last of it is sent when the application stops.
    let log = application.stop().await;
    assert!(!log.contains("a-key-for-the-collector"), "{log}");

    let received = received.lock().unwrap();
    assert!(received
        .keys
        .iter()
        .all(|key| key == "a-key-for-the-collector"));
    let resource = received.traces[0].resource_spans[0]
        .resource
        .as_ref()
        .unwrap();
    assert_eq!(
        value(&resource.attributes, "service.name").unwrap(),
        "operations"
    );
    assert_eq!(
        value(&resource.attributes, "service.version").unwrap(),
        "3.1.4"
    );
    assert_eq!(
        value(&resource.attributes, "deployment.environment.name").unwrap(),
        "test"
    );

    let spans = received
        .traces
        .iter()
        .flat_map(|message| &message.resource_spans)
        .flat_map(|spans| &spans.scope_spans)
        .flat_map(|spans| &spans.spans)
        .collect::<Vec<_>>();
    let named = |name: &str| -> &Span {
        spans
            .iter()
            .find(|span| span.name == name)
            .unwrap_or_else(|| {
                let names = spans.iter().map(|span| &span.name).collect::<Vec<_>>();
                panic!("no span is called {name}: {names:?}")
            })
    };

    // One trace from the caller through the service to the database.
    let request = named("GET /notes");
    let service = named("read");
    let query = named("SELECT notes");
    assert_eq!(hex(&request.trace_id), TRACE);
    assert_eq!(hex(&request.parent_span_id), "00f067aa0ba902b7");
    assert_eq!(service.trace_id, request.trace_id);
    assert_eq!(service.parent_span_id, request.span_id);
    assert_eq!(query.trace_id, request.trace_id);
    assert_eq!(query.parent_span_id, service.span_id);
    assert_eq!((request.kind, query.kind), (2, 3), "a server and a client");

    // The names of the semantic conventions of OpenTelemetry.
    for (name, expected) in [
        ("http.request.method", "GET"),
        ("http.route", "/notes"),
        ("http.response.status_code", "200"),
        ("url.scheme", "http"),
        ("network.protocol.version", "1.1"),
    ] {
        assert_eq!(
            value(&request.attributes, name).as_deref(),
            Some(expected),
            "{name}"
        );
    }
    for (name, expected) in [
        ("db.system.name", "sqlite"),
        ("db.operation.name", "SELECT"),
        ("db.collection.name", "notes"),
    ] {
        assert_eq!(
            value(&query.attributes, name).as_deref(),
            Some(expected),
            "{name}"
        );
    }
    assert!(value(&query.attributes, "db.query.text")
        .unwrap()
        .starts_with("select"));

    // Errors are marked, and the id in the answer finds them.
    let broken = named("GET /broken");
    assert_eq!(hex(&broken.trace_id), problem["traceId"].as_str().unwrap());
    assert_eq!(broken.status.as_ref().unwrap().code, 2);
    assert_eq!(value(&broken.attributes, "error.type").unwrap(), "500");
    assert_eq!(named("SELECT nowhere").status.as_ref().unwrap().code, 2);

    // One trace, through a client, another request, a message and a job.
    let mut parent = named("GET /far");
    let path = [
        ("GET /notes", 3),
        ("GET /notes", 2),
        ("read", 1),
        ("SELECT notes", 3),
    ];
    for (name, kind) in path {
        parent = spans
            .iter()
            .find(|span| {
                span.parent_span_id == parent.span_id && span.name == name && span.kind == kind
            })
            .unwrap_or_else(|| panic!("{name} does not come after {}", parent.name));
    }
    let mut parent = named("GET /far");
    for (name, kind) in [
        ("send notes.read", 4),
        ("process notes.read", 5),
        ("job tidy", 5),
        ("SELECT notes", 3),
    ] {
        parent = spans
            .iter()
            .find(|span| {
                span.parent_span_id == parent.span_id && span.name == name && span.kind == kind
            })
            .unwrap_or_else(|| panic!("{name} does not come after {}", parent.name));
        assert_eq!(parent.trace_id, named("GET /far").trace_id);
    }

    // A job has a trace of its own, with its statements.
    let job = named("job count");
    assert!(spans
        .iter()
        .any(|span| span.parent_span_id == job.span_id && span.name.starts_with("SELECT")));

    let records = received
        .logs
        .iter()
        .flat_map(|message| &message.resource_logs)
        .flat_map(|logs| &logs.scope_logs)
        .flat_map(|logs| &logs.log_records)
        .collect::<Vec<_>>();
    let line = records
        .iter()
        .find(|record| format!("{:?}", record.body).contains("reading notes"))
        .expect("the log line, although the log itself starts at `warn`");
    assert_eq!(line.trace_id, request.trace_id);
    assert_eq!(line.span_id, service.span_id);

    let metrics = received
        .metrics
        .iter()
        .flat_map(|message| &message.resource_metrics)
        .flat_map(|metrics| &metrics.scope_metrics)
        .flat_map(|metrics| &metrics.metrics)
        .map(|metric| metric.name.as_str())
        .collect::<Vec<_>>();
    for name in [
        "http.server.request.duration",
        "db.client.operation.duration",
        "db.client.connection.count",
    ] {
        assert!(metrics.contains(&name), "{name} is missing in {metrics:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_collector_that_is_gone_does_not_matter() {
    let application =
        process::Application::start(&[("SCAFRA_TELEMETRY_ENDPOINT", "http://127.0.0.1:9")]).await;
    let answer = reqwest::get(application.url("/notes")).await.unwrap();
    assert_eq!(answer.status(), 200);
    let started = std::time::Instant::now();
    application.stop().await;
    assert!(started.elapsed().as_secs() < 8);
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
