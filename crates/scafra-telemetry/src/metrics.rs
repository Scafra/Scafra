//! Sends the measurements of Scafra in the format of OTLP.

use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{SystemTime, UNIX_EPOCH},
};

use opentelemetry_http::HttpClient;
use opentelemetry_proto::tonic::{
    collector::metrics::v1::ExportMetricsServiceRequest,
    common::v1::{any_value, AnyValue, InstrumentationScope, KeyValue},
    metrics::v1::{
        metric, number_data_point, AggregationTemporality, Gauge, Histogram, HistogramDataPoint,
        Metric, NumberDataPoint, ResourceMetrics, ScopeMetrics, Sum,
    },
    resource::v1::Resource,
};
use prost::Message;
use scafra_foundation::metrics::{MetricData, MetricFamily, Metrics, BUCKETS};

use crate::sender::Sender;

pub(crate) struct Reporter {
    address: String,
    headers: HashMap<String, String>,
    sender: Sender,
    metrics: Arc<Metrics>,
    resource: Vec<(String, String)>,
    started: u64,
    failing: AtomicBool,
}

fn nanos(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).map_or(0, |since| {
        u64::try_from(since.as_nanos()).unwrap_or(u64::MAX)
    })
}

fn text(name: &str, value: &str) -> KeyValue {
    KeyValue {
        key: name.to_owned(),
        value: Some(AnyValue {
            value: Some(any_value::Value::StringValue(value.to_owned())),
        }),
        ..KeyValue::default()
    }
}

impl Reporter {
    pub(crate) fn new(
        address: String,
        headers: HashMap<String, String>,
        sender: Sender,
        metrics: Arc<Metrics>,
        resource: Vec<(String, String)>,
    ) -> Self {
        Self {
            address,
            headers,
            sender,
            metrics,
            resource,
            started: nanos(SystemTime::now()),
            failing: AtomicBool::new(false),
        }
    }

    /// The numbers grow from the start of the program, so a report that is lost
    /// is made up for by the next one.
    pub(crate) async fn report(&self) {
        let body = self.message().encode_to_vec();
        let mut request = http::Request::post(&self.address)
            .header(http::header::CONTENT_TYPE, "application/x-protobuf");
        for (name, value) in &self.headers {
            request = request.header(name, value);
        }
        let problem = match request.body(body.into()) {
            Ok(request) => match self.sender.send_bytes(request).await {
                Ok(response) if response.status().is_success() => None,
                Ok(response) => Some(format!("the collector answered {}", response.status())),
                Err(error) => Some(error.to_string()),
            },
            Err(error) => Some(error.to_string()),
        };
        match problem {
            // Once is enough until it works again.
            Some(problem) => {
                if !self.failing.swap(true, Ordering::Relaxed) {
                    tracing::warn!(problem, "metrics could not be sent");
                }
            }
            None => self.failing.store(false, Ordering::Relaxed),
        }
    }

    fn message(&self) -> ExportMetricsServiceRequest {
        let now = nanos(SystemTime::now());
        ExportMetricsServiceRequest {
            resource_metrics: vec![ResourceMetrics {
                resource: Some(Resource {
                    attributes: self
                        .resource
                        .iter()
                        .map(|(name, value)| text(name, value))
                        .collect(),
                    ..Resource::default()
                }),
                scope_metrics: vec![ScopeMetrics {
                    scope: Some(InstrumentationScope {
                        name: "scafra".to_owned(),
                        version: env!("CARGO_PKG_VERSION").to_owned(),
                        ..InstrumentationScope::default()
                    }),
                    metrics: self
                        .metrics
                        .snapshot()
                        .into_iter()
                        .map(|family| metric(family, self.started, now))
                        .collect(),
                    ..ScopeMetrics::default()
                }],
                ..ResourceMetrics::default()
            }],
        }
    }
}

fn labels(labels: &[(&'static str, String)]) -> Vec<KeyValue> {
    labels
        .iter()
        .map(|(name, value)| text(name, value))
        .collect()
}

fn metric(family: MetricFamily, started: u64, now: u64) -> Metric {
    let number = |labels: Vec<KeyValue>, value| NumberDataPoint {
        attributes: labels,
        start_time_unix_nano: started,
        time_unix_nano: now,
        value: Some(value),
        ..NumberDataPoint::default()
    };
    let cumulative = AggregationTemporality::Cumulative as i32;
    let data = match family.data {
        MetricData::Counter(points) => metric::Data::Sum(Sum {
            data_points: points
                .iter()
                .map(|point| {
                    let value = i64::try_from(point.value).unwrap_or(i64::MAX);
                    number(
                        labels(&point.labels),
                        number_data_point::Value::AsInt(value),
                    )
                })
                .collect(),
            aggregation_temporality: cumulative,
            is_monotonic: true,
        }),
        MetricData::Gauge(points) => metric::Data::Gauge(Gauge {
            data_points: points
                .iter()
                .map(|point| {
                    number(
                        labels(&point.labels),
                        number_data_point::Value::AsDouble(point.value),
                    )
                })
                .collect(),
        }),
        MetricData::Histogram(points) => metric::Data::Histogram(Histogram {
            data_points: points
                .into_iter()
                .map(|point| HistogramDataPoint {
                    attributes: labels(&point.labels),
                    start_time_unix_nano: started,
                    time_unix_nano: now,
                    count: point.value.count,
                    sum: Some(point.value.sum),
                    bucket_counts: point.value.buckets,
                    explicit_bounds: BUCKETS.to_vec(),
                    ..HistogramDataPoint::default()
                })
                .collect(),
            aggregation_temporality: cumulative,
        }),
    };
    Metric {
        name: family.name.to_owned(),
        description: family.help.to_owned(),
        unit: family.unit.to_owned(),
        data: Some(data),
        ..Metric::default()
    }
}
