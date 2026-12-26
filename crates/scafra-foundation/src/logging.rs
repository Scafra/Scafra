use std::{
    env,
    fmt::{self, Display, Formatter},
    io::IsTerminal,
    str::FromStr,
    sync::{Mutex, OnceLock, PoisonError},
};

use crate::backtrace::set_backtrace_enabled;
use serde::{de::Error as _, Deserialize, Deserializer, Serialize};
use tracing::{Event, Subscriber};
use tracing_subscriber::{
    fmt::{
        format::{FormatEvent, FormatFields, Writer},
        writer::BoxMakeWriter,
        FmtContext,
    },
    layer::SubscriberExt,
    registry::LookupSpan,
    reload,
    util::SubscriberInitExt,
    EnvFilter, Layer, Registry,
};

#[derive(Debug, Clone, Copy, Default)]
struct ScafraEventFormatter;

impl<S, N> FormatEvent<S, N> for ScafraEventFormatter
where
    S: Subscriber + for<'a> LookupSpan<'a>,
    N: for<'a> FormatFields<'a> + 'static,
{
    fn format_event(
        &self,
        context: &FmtContext<'_, S, N>,
        mut writer: Writer<'_>,
        event: &Event<'_>,
    ) -> fmt::Result {
        let ansi = writer.has_ansi_escapes();
        let mut formatted = String::new();
        tracing_subscriber::fmt::format().format_event(
            context,
            Writer::new(&mut formatted),
            event,
        )?;

        let label = if event.metadata().target() == "scafra::startup" {
            ("STARTUP", "36")
        } else {
            match *event.metadata().level() {
                tracing::Level::ERROR => ("ERROR", "31"),
                tracing::Level::WARN => ("WARN", "33"),
                tracing::Level::INFO => ("INFO", "38;5;208"),
                tracing::Level::DEBUG => ("DEBUG", "34"),
                tracing::Level::TRACE => ("TRACE", "35"),
            }
        };
        let rendered_label = if ansi {
            format!("\x1b[{}m{}\x1b[0m", label.1, label.0)
        } else {
            label.0.to_owned()
        };
        formatted = formatted.replacen(" INFO ", &format!(" {} ", rendered_label), 1);
        std::fmt::Write::write_str(&mut writer.by_ref(), &formatted)
    }
}

/// Logging levels understood by Scafra configuration.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    /// Nothing.
    Off,
    /// What needs somebody.
    Error,
    /// What can become a problem.
    Warn,
    /// What the application does.
    #[default]
    Info,
    /// What helps to find a mistake.
    Debug,
    /// Everything.
    Trace,
}

impl LogLevel {
    /// Returns the level as a `tracing-subscriber` directive.
    pub const fn directive(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Error => "error",
            Self::Warn => "warn",
            Self::Info => "info",
            Self::Debug => "debug",
            Self::Trace => "trace",
        }
    }
}

impl Display for LogLevel {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.directive())
    }
}

/// Keeps simple string comparisons source-compatible with the original
/// string-valued configuration field while callers migrate to `LogLevel`.
impl PartialEq<&str> for LogLevel {
    fn eq(&self, other: &&str) -> bool {
        self.directive() == *other
    }
}

impl FromStr for LogLevel {
    type Err = LoggingConfigError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "off" | "none" => Ok(Self::Off),
            "error" => Ok(Self::Error),
            "warn" | "warning" => Ok(Self::Warn),
            "info" => Ok(Self::Info),
            "debug" => Ok(Self::Debug),
            "trace" => Ok(Self::Trace),
            _ => Err(LoggingConfigError::InvalidLevel),
        }
    }
}

impl<'de> Deserialize<'de> for LogLevel {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)
            .map_err(|_| D::Error::custom("invalid logging level"))?;
        value.parse().map_err(D::Error::custom)
    }
}

/// Controls when internal error events include a captured Rust backtrace.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum BacktraceMode {
    /// Never.
    #[default]
    Off,
    /// With each error.
    Errors,
}

impl FromStr for BacktraceMode {
    type Err = LoggingConfigError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "off" | "none" | "false" => Ok(Self::Off),
            "error" | "errors" | "on" | "true" => Ok(Self::Errors),
            _ => Err(LoggingConfigError::InvalidBacktrace),
        }
    }
}

impl<'de> Deserialize<'de> for BacktraceMode {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)
            .map_err(|_| D::Error::custom("invalid logging backtrace mode"))?;
        value.parse().map_err(D::Error::custom)
    }
}

/// The logging portion of the application configuration.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LoggingConfig {
    /// How much is logged.
    #[serde(default)]
    pub level: LogLevel,
    /// When a stack trace is logged.
    #[serde(default)]
    pub backtrace: BacktraceMode,
    /// How log lines are written.
    #[serde(default)]
    pub format: LogFormat,
}

/// The shape of a log line.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum LogFormat {
    /// Readable text in a debug build and JSON in a release build.
    #[default]
    Auto,
    /// For people.
    Text,
    /// One JSON object for each line.
    Json,
}

impl LogFormat {
    fn is_json(self) -> bool {
        match self {
            Self::Auto => !cfg!(debug_assertions),
            Self::Text => false,
            Self::Json => true,
        }
    }
}

impl LoggingConfig {
    /// Creates a configuration using a textual level, useful for compatibility
    /// entry points that historically accepted `&str`.
    pub fn with_level(level: impl AsRef<str>) -> Result<Self, LoggingConfigError> {
        Ok(Self {
            level: level.as_ref().parse()?,
            ..Self::default()
        })
    }
}

/// Errors raised while decoding the shared logging configuration.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum LoggingConfigError {
    /// The level is not one of those that exist.
    #[error("invalid logging level; expected off, error, warn, info, debug, or trace")]
    InvalidLevel,

    /// The value for stack traces is not one of those that exist.
    #[error("invalid logging backtrace mode; expected off or errors")]
    InvalidBacktrace,
}

/// Runtime logging is initialized once by the standard Scafra runner.
///
/// `RUST_LOG` is an explicit environment override for advanced
/// `tracing-subscriber` directives. Otherwise the configured simple level is
/// used. Repeated calls are harmless, which keeps lower-level escape hatches
/// and tests compatible with the standard runner.
pub fn init_runtime_logging(config: &LoggingConfig) {
    init_runtime_logging_with_directive(config, None);
}

/// Runtime initialization variant used by compatibility entry points that
/// historically accepted a textual `tracing-subscriber` directive.
pub fn init_runtime_logging_with_directive(
    config: &LoggingConfig,
    override_directive: Option<&str>,
) {
    init_logging(
        config,
        override_directive,
        BoxMakeWriter::new(std::io::stdout),
        None,
    );
}

/// Sees every event and span, whatever the level of the log is, and must have
/// a filter of its own.
pub type LogLayer = Box<dyn Layer<Registry> + Send + Sync>;

/// Like [`init_runtime_logging`], with a layer that sends telemetry.
pub fn init_runtime_logging_with_layer(config: &LoggingConfig, layer: Option<LogLayer>) {
    init_logging(config, None, BoxMakeWriter::new(std::io::stdout), layer);
}

/// For command line tools, whose answer goes to the standard output.
pub fn init_tool_logging(config: &LoggingConfig) {
    init_logging(config, None, BoxMakeWriter::new(std::io::stderr), None);
}

/// Changes the filter of the log while the application runs.
struct Filter {
    change: Box<dyn Fn(EnvFilter) -> bool + Send + Sync>,
    text: Mutex<String>,
}

static FILTER: OnceLock<Filter> = OnceLock::new();

/// What the log shows now, such as `info,shop::orders=debug`. `None` when the
/// application did not start its log with Scafra.
pub fn log_filter() -> Option<String> {
    FILTER.get().map(|filter| {
        filter
            .text
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    })
}

/// Changes what the log shows, until the application stops. The text has the
/// form of `RUST_LOG`.
pub fn set_log_filter(text: &str) -> Result<(), LogFilterError> {
    let text = text.trim();
    let new = EnvFilter::builder()
        .parse(text)
        .map_err(|_| LogFilterError::Invalid)?;
    if text.is_empty() {
        return Err(LogFilterError::Invalid);
    }
    let filter = FILTER.get().ok_or(LogFilterError::NoLog)?;
    let mut current = filter.text.lock().unwrap_or_else(PoisonError::into_inner);
    if !(filter.change)(new) {
        return Err(LogFilterError::NoLog);
    }
    text.clone_into(&mut current);
    Ok(())
}

/// Applies a new `logging.level` while the application runs. `RUST_LOG` still
/// wins, so with it nothing changes and the answer is `false`.
pub fn change_log_level(level: LogLevel) -> Result<bool, LogFilterError> {
    if env::var_os("RUST_LOG").is_some_and(|value| !value.is_empty()) {
        return Ok(false);
    }
    set_log_filter(level.directive()).map(|()| true)
}

/// Why the filter of the log was not changed.
#[derive(Debug, Clone, Copy, thiserror::Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum LogFilterError {
    /// The filter cannot be read.
    #[error("write a level such as `debug`, or a level for each module such as `info,shop::orders=debug`")]
    Invalid,

    /// The log was not started by Scafra, so it cannot be changed.
    #[error("the application did not start its log with Scafra")]
    NoLog,
}

fn init_logging(
    config: &LoggingConfig,
    override_directive: Option<&str>,
    writer: BoxMakeWriter,
    layer: Option<LogLayer>,
) {
    set_backtrace_enabled(matches!(config.backtrace, BacktraceMode::Errors));
    let rust_log = env::var("RUST_LOG").ok();
    let directive = runtime_directive(config, rust_log.as_deref(), override_directive);
    let filter = EnvFilter::new(&directive);
    let change = match layer {
        // The filter of the log decides for everything, so what it leaves out
        // costs nothing.
        None => {
            let (filter, handle) = reload::Layer::new(filter);
            tracing_subscriber::registry()
                .with(filter)
                .with(lines(config, writer))
                .try_init()
                .map(|()| changer(handle))
        }
        Some(layer) => {
            let (filter, handle) = reload::Layer::new(filter);
            tracing_subscriber::registry()
                .with(layer)
                .with(lines(config, writer).with_filter(filter))
                .try_init()
                .map(|()| changer(handle))
        }
    };
    if let Ok(change) = change {
        let _ = FILTER.set(Filter {
            change,
            text: Mutex::new(directive),
        });
    }
}

fn changer<S: 'static>(
    handle: reload::Handle<EnvFilter, S>,
) -> Box<dyn Fn(EnvFilter) -> bool + Send + Sync> {
    Box::new(move |filter| handle.reload(filter).is_ok())
}

fn lines<S>(config: &LoggingConfig, writer: BoxMakeWriter) -> Box<dyn Layer<S> + Send + Sync>
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    let color = std::io::stdout().is_terminal()
        && env::var_os("NO_COLOR").is_none_or(|value| value.is_empty());
    let lines = tracing_subscriber::fmt::layer()
        .with_writer(writer)
        .with_ansi(color);
    if config.format.is_json() {
        let lines = lines
            .fmt_fields(crate::json_log::JsonFields)
            .event_format(crate::json_log::JsonLines);
        Box::new(crate::json_log::Requests::new().and_then(lines))
    } else {
        Box::new(lines.event_format(ScafraEventFormatter))
    }
}

fn runtime_directive(
    config: &LoggingConfig,
    rust_log: Option<&str>,
    override_directive: Option<&str>,
) -> String {
    let candidate = rust_log
        .or(override_directive)
        .unwrap_or(config.level.directive());
    EnvFilter::try_new(candidate)
        .map(|_| candidate.to_owned())
        .unwrap_or_else(|_| config.level.directive().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_supported_levels_and_aliases() {
        assert_eq!("debug".parse::<LogLevel>().unwrap(), LogLevel::Debug);
        assert_eq!("WARNING".parse::<LogLevel>().unwrap(), LogLevel::Warn);
        assert_eq!("none".parse::<LogLevel>().unwrap(), LogLevel::Off);
        assert!("verbose".parse::<LogLevel>().is_err());
    }

    #[test]
    fn parses_error_backtrace_policy() {
        assert_eq!(
            "errors".parse::<BacktraceMode>().unwrap(),
            BacktraceMode::Errors
        );
        assert_eq!(
            "false".parse::<BacktraceMode>().unwrap(),
            BacktraceMode::Off
        );
    }

    #[test]
    fn logging_config_defaults_to_info_without_backtraces() {
        assert_eq!(LoggingConfig::default().level, LogLevel::Info);
        assert_eq!(LoggingConfig::default().backtrace, BacktraceMode::Off);
    }

    #[test]
    fn invalid_rust_log_falls_back_without_echoing_input() {
        let invalid_rust_log = "scafra-secret[invalid";
        let config = LoggingConfig {
            level: LogLevel::Warn,
            ..LoggingConfig::default()
        };

        let directive = runtime_directive(&config, Some(invalid_rust_log), None);

        assert_eq!(directive, "warn");
        assert!(!directive.contains(invalid_rust_log));
    }

    #[test]
    fn invalid_compatibility_directive_falls_back_without_echoing_input() {
        let invalid_directive = "compat-secret[invalid";
        let config = LoggingConfig {
            level: LogLevel::Debug,
            ..LoggingConfig::default()
        };

        let directive = runtime_directive(&config, None, Some(invalid_directive));

        assert_eq!(directive, "debug");
        assert!(!directive.contains(invalid_directive));
    }

    #[test]
    fn the_filter_can_be_changed_while_the_application_runs() {
        init_runtime_logging_with_directive(&LoggingConfig::default(), Some("warn"));
        assert_eq!(log_filter().as_deref(), Some("warn"));
        assert!(!tracing::enabled!(target: "shop::orders", tracing::Level::DEBUG));
        set_log_filter("info,shop::orders=debug").unwrap();
        assert!(tracing::enabled!(target: "shop::orders", tracing::Level::DEBUG));
        assert!(!tracing::enabled!(target: "shop::stock", tracing::Level::DEBUG));
        assert_eq!(set_log_filter("shop=loud"), Err(LogFilterError::Invalid));
        assert_eq!(log_filter().as_deref(), Some("info,shop::orders=debug"));
    }

    #[test]
    fn invalid_logging_values_are_redacted_from_diagnostics() {
        let secret = "db-password-that-must-not-appear";
        let level_error = secret.parse::<LogLevel>().unwrap_err().to_string();
        let backtrace_error = secret.parse::<BacktraceMode>().unwrap_err().to_string();

        assert!(
            !level_error.contains(secret),
            "level leaked in: {level_error}"
        );
        assert!(
            !backtrace_error.contains(secret),
            "backtrace mode leaked in: {backtrace_error}"
        );
    }
}
