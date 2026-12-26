//! Logs, metrics and traces for an OpenTelemetry collector.
//!
//! ```yaml
//! telemetry:
//!   endpoint: http://localhost:4318
//! ```
//!
//! Without an address nothing is sent. The variables of OpenTelemetry work
//! too: `OTEL_EXPORTER_OTLP_ENDPOINT`, `OTEL_EXPORTER_OTLP_HEADERS`,
//! `OTEL_SERVICE_NAME`, `OTEL_RESOURCE_ATTRIBUTES` and `OTEL_SDK_DISABLED`.
//!
//! Requests, statements for the database and jobs have spans already. Give
//! your own functions one with `#[tracing::instrument]`.

use std::{collections::BTreeMap, time::Duration};

pub use scafra_telemetry::{Options, Telemetry, TelemetryError};
use serde::{Deserialize, Serialize};

use crate::{__private::GraphContext, foundation::Secret, Config, ConfigError};

/// The section `telemetry` of the configuration.
#[derive(Debug, Clone, Serialize, Deserialize, Config)]
#[config(prefix = "telemetry")]
#[serde(default, deny_unknown_fields)]
pub struct TelemetrySettings {
    /// Whether anything is sent.
    pub enabled: bool,
    /// The address of the collector for OTLP over HTTP.
    pub endpoint: Option<String>,
    /// For every request to the collector, such as a key.
    pub headers: BTreeMap<String, Secret>,
    /// The name of the application in `Cargo.toml`, unless you give another.
    pub service_name: Option<String>,
    /// More about this instance, such as `deployment.environment.name`.
    pub attributes: BTreeMap<String, String>,
    /// Whether traces are sent.
    pub traces: bool,
    /// Whether metrics are sent.
    pub metrics: bool,
    /// Whether logs are sent.
    pub logs: bool,
    /// The part of the traces that begin here and are kept, from 0 to 1.
    pub sample_ratio: f64,
    /// How often metrics are sent.
    pub metrics_interval_seconds: u64,
}

impl Default for TelemetrySettings {
    fn default() -> Self {
        Self {
            enabled: true,
            endpoint: None,
            headers: BTreeMap::new(),
            service_name: None,
            attributes: BTreeMap::new(),
            traces: true,
            metrics: true,
            logs: true,
            sample_ratio: 1.0,
            metrics_interval_seconds: 60,
        }
    }
}

pub(crate) fn settings(context: &GraphContext) -> Result<TelemetrySettings, ConfigError> {
    let mut settings = (*crate::__private::load_settings::<TelemetrySettings>(context)?).clone();
    if !(0.0..=1.0).contains(&settings.sample_ratio) {
        return Err(ConfigError::Validation(
            "`telemetry.sample_ratio`: must be from 0 to 1".to_owned(),
        ));
    }
    let variable = |name| std::env::var(name).ok().filter(|value| !value.is_empty());
    if variable("OTEL_SDK_DISABLED").as_deref() == Some("true") {
        settings.enabled = false;
    }
    if settings.endpoint.is_none() {
        settings.endpoint = variable("OTEL_EXPORTER_OTLP_ENDPOINT");
    }
    if settings.service_name.is_none() {
        settings.service_name = variable("OTEL_SERVICE_NAME");
    }
    for (name, value) in pairs(variable("OTEL_EXPORTER_OTLP_HEADERS")) {
        settings.headers.entry(name).or_insert_with(|| value.into());
    }
    for (name, value) in pairs(variable("OTEL_RESOURCE_ATTRIBUTES")) {
        settings.attributes.entry(name).or_insert(value);
    }
    Ok(settings)
}

/// `name=value,name=value`
fn pairs(text: Option<String>) -> Vec<(String, String)> {
    text.unwrap_or_default()
        .split(',')
        .filter_map(|pair| pair.split_once('='))
        .map(|(name, value)| {
            (
                name.trim().to_owned(),
                value.trim().replace("%20", " ").replace("%3D", "="),
            )
        })
        .collect()
}

/// Starts the log, and what sends it and the rest to a collector. Problems with
/// telemetry never keep the application from running.
pub(crate) fn start(context: &GraphContext) -> Result<Option<Telemetry>, ConfigError> {
    let logging = &context.config()?.logging;
    let settings = settings(context)?;
    let endpoint = settings.endpoint.filter(|_| settings.enabled);
    let Some(endpoint) = endpoint else {
        scafra_foundation::init_runtime_logging(logging);
        return Ok(None);
    };
    let info = context.runtime().info();
    let options = Options {
        endpoint,
        headers: settings
            .headers
            .iter()
            .map(|(name, value)| (name.clone(), value.expose().to_owned()))
            .collect(),
        service_name: settings
            .service_name
            .unwrap_or_else(|| info.map_or("unknown_service", |info| info.name).to_owned()),
        service_version: info.map_or("", |info| info.version).to_owned(),
        attributes: settings.attributes.into_iter().collect(),
        traces: settings.traces,
        metrics: settings.metrics,
        logs: settings.logs,
        sample_ratio: settings.sample_ratio,
        metrics_interval: Duration::from_secs(settings.metrics_interval_seconds),
    };
    match Telemetry::start(&options, context.runtime().metrics().clone()) {
        Ok((telemetry, layer)) => {
            scafra_foundation::init_runtime_logging_with_layer(logging, layer);
            crate::startup!(endpoint = %options.endpoint, "telemetry is sent with OpenTelemetry");
            Ok(Some(telemetry))
        }
        Err(error) => {
            scafra_foundation::init_runtime_logging(logging);
            crate::error!(%error, "telemetry could not be started");
            Ok(None)
        }
    }
}

/// Time to send what is left when the application stops.
pub(crate) const PATIENCE: Duration = Duration::from_secs(3);
