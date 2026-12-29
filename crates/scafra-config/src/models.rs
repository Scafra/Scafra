use crate::sources::Config;
#[cfg(feature = "actuator")]
use scafra_actuator::ActuatorConfig;
use scafra_foundation::LoggingConfig;
#[cfg(feature = "scheduler")]
use scafra_scheduler::SchedulerConfig;
#[cfg(feature = "security")]
use scafra_security::SecurityConfig;
/// HTTP listener and resource policies resolved once during startup.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct ServerConfig {
    /// The address to listen on.
    pub host: String,
    /// The port to listen on.
    pub port: u16,
    /// Handler deadline in seconds. Explicit `null` disables it; omission uses 30 seconds.
    #[serde(rename = "timeout", alias = "request_timeout_seconds")]
    pub request_timeout_seconds: Option<u64>,
    /// Global hard ceiling, including raw and streamed request bodies.
    pub max_request_body_bytes: usize,
    /// How long a client may take to send the headers.
    pub header_read_timeout_seconds: u64,
    /// How long a connection may be silent.
    pub idle_timeout_seconds: u64,
    /// How many connections the kernel keeps ready before the server accepts
    /// them. Linux caps it at `net.core.somaxconn`.
    pub listen_backlog: u32,
    /// How many clients can be connected.
    pub max_connections: usize,
    /// Whether a connection over `max_connections` is answered with `503` and
    /// closed; with TLS it is closed without a handshake. `false` leaves it
    /// waiting in the backlog of the system until a connection is closed, as
    /// in 2.0.1.
    pub reject_overflow: bool,
    /// How many connections over `max_connections` can be answered at once.
    /// Those over this are closed without an answer.
    pub max_overflow_connections: usize,
    /// The `Retry-After` of the `503` for a connection over the limit.
    pub overflow_retry_after_seconds: u64,
    /// How long a connection over the limit can take to send its request,
    /// read the `503` and close.
    pub overflow_timeout_seconds: u64,
    /// How large the headers of a request may be together.
    pub max_header_bytes: usize,
    /// Whether a connection is used for several requests.
    pub http1_keep_alive: bool,
    /// How many headers a request can have.
    pub http1_max_headers: usize,
    /// How many requests can run in one connection.
    pub http2_max_concurrent_streams: u32,
    /// Shape of error responses.
    pub error_format: ErrorFormat,
    /// Adds conservative browser protection headers to every response.
    pub security_headers: bool,
    /// Compresses responses when the client accepts it.
    pub compression: bool,
    /// Which other sites may use the API from a browser.
    pub cors: CorsConfig,
    /// How often one address can call the application, such as `300/1m`.
    /// There is no limit by default.
    pub rate_limit: Option<String>,
    /// Addresses and networks of proxies, such as `10.0.0.0/8`. They are
    /// believed when they name the client in `X-Forwarded-For`.
    pub trusted_proxies: Vec<String>,
    /// How a client chooses a version of the API.
    pub versioning: VersioningConfig,
    /// HTTPS without a proxy. Needs the feature `tls`.
    pub tls: TlsConfig,
    /// What a web socket, a stream of events or a gRPC stream does when the
    /// login that opened it runs out. Either way it is no longer for the user.
    pub login_expiry: LoginExpiry,
}

/// Where the certificate of the server is. Both files are PEM.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct TlsConfig {
    /// The certificate, and after it those that signed it.
    pub certificate: Option<String>,
    /// The file with its private key, as PEM.
    pub key: Option<String>,
    /// The certificates that clients must be signed by. With it a client has to
    /// show who it is before the first request, which is called mTLS.
    pub client_ca: Option<String>,
    /// Whether a client without a certificate may connect.
    pub client_certificates: ClientCertificates,
    /// An experiment: answers with HTTP/3 too, over UDP on the same port. Needs
    /// the feature `http3`.
    pub http3: bool,
    /// The port that clients of HTTP/3 see, when it is not `server.port`.
    pub http3_public_port: Option<u16>,
    /// How often the files are looked at. New ones are used without a restart.
    pub reload_seconds: u64,
}

/// Whether a client without a certificate may connect.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum ClientCertificates {
    /// It may not.
    #[default]
    Required,
    /// It may, and has to say in another way who it is. A certificate that is
    /// not valid is still refused.
    Optional,
}

impl Default for TlsConfig {
    fn default() -> Self {
        Self {
            certificate: None,
            key: None,
            client_ca: None,
            client_certificates: ClientCertificates::Required,
            http3: false,
            http3_public_port: None,
            reload_seconds: 60,
        }
    }
}

impl TlsConfig {
    /// The two files, when HTTPS is on.
    pub fn files(&self) -> Option<(&str, &str)> {
        Some((self.certificate.as_deref()?, self.key.as_deref()?))
    }

    fn problem(&self) -> Option<ValidationError> {
        if self.certificate.is_some() != self.key.is_some() {
            let missing = if self.key.is_none() {
                "server.tls.key"
            } else {
                "server.tls.certificate"
            };
            return Some(invalid(
                missing,
                "is needed too, because the certificate and the key belong together",
            ));
        }
        if self.client_ca.is_some() && self.certificate.is_none() {
            return Some(invalid(
                "server.tls.client_ca",
                "needs `server.tls.certificate` and `server.tls.key` too",
            ));
        }
        if self.http3 && self.certificate.is_none() {
            return Some(invalid(
                "server.tls.http3",
                "needs `server.tls.certificate` and `server.tls.key`, because HTTP/3 is always encrypted",
            ));
        }
        if self.client_ca.is_none() && self.client_certificates == ClientCertificates::Optional {
            return Some(invalid(
                "server.tls.client_certificates",
                "says nothing without `server.tls.client_ca`",
            ));
        }
        (!(1..=86_400).contains(&self.reload_seconds))
            .then(|| invalid("server.tls.reload_seconds", "must be between 1 and 86400"))
    }
}

/// What open work does when its login runs out: the `exp` of a token, the end
/// of a session or of an API key.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum LoginExpiry {
    /// It ends: a web socket is closed with code 1008, events stop, and a gRPC
    /// stream ends with `UNAUTHENTICATED`.
    #[default]
    Close,
    /// It goes on without a user: `CurrentUser::current()` is `None`, so
    /// `#[authorize]` refuses, and no tenant is known from the user.
    Forget,
}

/// How errors are written to the client.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum ErrorFormat {
    /// `application/problem+json` as described by RFC 9457.
    #[default]
    Problem,
    /// `{"code":"...","message":"..."}` as in Scafra 0.1.
    Legacy,
}

/// Where a client writes the version of the API that it wants.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum VersionSource {
    /// `/v2/orders`, or where `{version}` stands in the path of the route.
    #[default]
    Path,
    /// `X-Api-Version: 2`.
    Header,
    /// `/orders?version=2`.
    Query,
    /// `Accept: application/json; version=2` or `application/vnd.shop.v2+json`.
    MediaType,
}

/// How versions of the API are chosen. Routes say which versions they answer
/// with `#[version(2)]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct VersioningConfig {
    /// Where the client says which version it wants.
    pub by: VersionSource,
    /// Name of the header or query parameter. `X-Api-Version` and `version`
    /// are used without it.
    pub name: Option<String>,
    /// Used when a client does not say a version. Without it the answer is 400.
    pub default: Option<u32>,
    /// Versions that will disappear. Their answers say so.
    pub deprecated: Vec<DeprecatedVersion>,
}

/// A version that clients should stop using.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct DeprecatedVersion {
    /// The version.
    pub version: u32,
    /// The day it became deprecated, for example `2026-01-31`.
    pub since: String,
    /// The day it stops working.
    #[serde(default)]
    pub sunset: Option<String>,
    /// A page that tells clients what to do.
    #[serde(default)]
    pub link: Option<String>,
}

/// Seconds since 1970 at the start of a day such as `2026-01-31`, in UTC.
pub fn day_in_seconds(day: &str) -> Option<u64> {
    let mut parts = day.split('-');
    let mut number = |length: usize| {
        let part = parts.next()?;
        (part.len() == length && part.bytes().all(|byte| byte.is_ascii_digit()))
            .then(|| part.parse::<u64>().ok())?
    };
    let (year, month, day) = (number(4)?, number(2)?, number(2)?);
    let leap = |year: u64| {
        year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400))
    };
    let days_in = |month: u64| match month {
        4 | 6 | 9 | 11 => 30,
        2 if leap(year) => 29,
        2 => 28,
        _ => 31,
    };
    if parts.next().is_some()
        || year < 1970
        || !(1..=12).contains(&month)
        || !(1..=days_in(month)).contains(&day)
    {
        return None;
    }
    let days = (1970..year)
        .map(|year| if leap(year) { 366 } else { 365 })
        .chain((1..month).map(days_in))
        .sum::<u64>()
        + day
        - 1;
    Some(days * 86_400)
}

impl VersioningConfig {
    /// The name of the header or query parameter.
    pub fn name(&self) -> &str {
        match (&self.name, self.by) {
            (Some(name), _) => name,
            (None, VersionSource::Query) => "version",
            (None, _) => "X-Api-Version",
        }
    }

    fn problem(&self) -> Option<ValidationError> {
        let name = self.name();
        if name.is_empty()
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        {
            return Some(invalid(
                "server.versioning.name",
                "must contain only letters, digits, `-` and `_`",
            ));
        }
        for version in &self.deprecated {
            if std::iter::once(&version.since)
                .chain(&version.sunset)
                .any(|day| day_in_seconds(day).is_none())
            {
                return Some(invalid(
                    "server.versioning.deprecated",
                    "`since` and `sunset` must be days such as 2026-01-31",
                ));
            }
            if version.link.as_ref().is_some_and(|link| {
                !(link.starts_with("https://") || link.starts_with("http://"))
                    || link
                        .bytes()
                        .any(|byte| !byte.is_ascii_graphic() || matches!(byte, b'<' | b'>' | b'"'))
            }) {
                return Some(invalid(
                    "server.versioning.deprecated",
                    "`link` must be an address such as https://example.com/upgrade",
                ));
            }
        }
        None
    }
}

/// Which other sites may call the application from a browser.
/// No site may by default.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct CorsConfig {
    /// Exact origins such as `https://shop.example.com`, or a single `*`.
    pub allowed_origins: Vec<String>,
    /// The methods that other sites may use.
    pub allowed_methods: Vec<String>,
    /// The headers that other sites may send.
    pub allowed_headers: Vec<String>,
    /// Response headers that scripts may read.
    pub exposed_headers: Vec<String>,
    /// Allows cookies and other credentials. Cannot be combined with `*`.
    pub allow_credentials: bool,
    /// How long a browser remembers it.
    pub max_age_seconds: u64,
}

impl Default for CorsConfig {
    fn default() -> Self {
        let list = |values: &[&str]| values.iter().map(|value| (*value).to_owned()).collect();
        Self {
            allowed_origins: Vec::new(),
            allowed_methods: list(&["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE"]),
            allowed_headers: list(&["authorization", "content-type", "x-request-id"]),
            exposed_headers: list(&["location", "x-request-id"]),
            allow_credentials: false,
            max_age_seconds: 600,
        }
    }
}

impl CorsConfig {
    fn problem(&self) -> Option<ValidationError> {
        let wildcard = self.allowed_origins.iter().any(|origin| origin == "*");
        if wildcard && self.allowed_origins.len() > 1 {
            return Some(invalid(
                "server.cors.allowed_origins",
                "`*` cannot be combined with other origins",
            ));
        }
        if wildcard && self.allow_credentials {
            return Some(invalid(
                "server.cors.allow_credentials",
                "cannot be combined with the origin `*`",
            ));
        }
        if self.allowed_origins.iter().any(|origin| {
            origin != "*"
                && !(["https://", "http://"].iter().any(|scheme| {
                    origin
                        .strip_prefix(scheme)
                        .is_some_and(|host| !host.is_empty() && !host.contains(['/', '*', ' ']))
                }))
        }) {
            return Some(invalid(
                "server.cors.allowed_origins",
                "must contain exact origins such as https://shop.example.com",
            ));
        }
        let token = |value: &String| {
            !value.is_empty()
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        };
        for (field, values) in [
            ("server.cors.allowed_methods", &self.allowed_methods),
            ("server.cors.allowed_headers", &self.allowed_headers),
            ("server.cors.exposed_headers", &self.exposed_headers),
        ] {
            if !values.iter().all(token) {
                return Some(invalid(field, "must contain exact names"));
            }
        }
        (self.max_age_seconds > 86_400).then(|| {
            invalid(
                "server.cors.max_age_seconds",
                "must be between 0 and 86400 seconds",
            )
        })
    }
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            host: default_host(),
            port: default_port(),
            request_timeout_seconds: Some(30),
            max_request_body_bytes: 1024 * 1024,
            header_read_timeout_seconds: 10,
            idle_timeout_seconds: 60,
            listen_backlog: 4096,
            max_connections: 10_000,
            reject_overflow: true,
            max_overflow_connections: 128,
            overflow_retry_after_seconds: 1,
            overflow_timeout_seconds: 1,
            max_header_bytes: 32768,
            http1_keep_alive: true,
            http1_max_headers: 100,
            http2_max_concurrent_streams: 200,
            error_format: ErrorFormat::default(),
            security_headers: true,
            compression: true,
            cors: CorsConfig::default(),
            rate_limit: None,
            trusted_proxies: Vec::new(),
            versioning: VersioningConfig::default(),
            tls: TlsConfig::default(),
            login_expiry: LoginExpiry::default(),
        }
    }
}

impl Config for ServerConfig {
    type Error = ValidationError;

    fn validate(&self) -> Result<(), Self::Error> {
        self.validation_problems()
            .into_iter()
            .next()
            .map_or(Ok(()), Err)
    }

    fn validation_problems(&self) -> Vec<ValidationError> {
        let mut problems = Vec::new();
        if self.host.trim().is_empty() {
            problems.push(invalid("server.host", "must not be empty"));
        } else if self.host.parse::<std::net::IpAddr>().is_err() {
            problems.push(invalid(
                "server.host",
                "must be an IPv4 or IPv6 address literal",
            ));
        }
        if self.port == 0 {
            problems.push(invalid("server.port", "must be greater than zero"));
        }
        if self
            .request_timeout_seconds
            .is_some_and(|seconds| !(1..=86400).contains(&seconds))
        {
            problems.push(invalid(
                "server.timeout",
                "must be between 1 and 86400 seconds, or null to disable",
            ));
        }
        for (field, value, minimum, maximum) in [
            (
                "server.max_request_body_bytes",
                self.max_request_body_bytes as u64,
                1,
                1073741824,
            ),
            (
                "server.header_read_timeout_seconds",
                self.header_read_timeout_seconds,
                1,
                3600,
            ),
            (
                "server.idle_timeout_seconds",
                self.idle_timeout_seconds,
                1,
                86400,
            ),
            (
                "server.max_connections",
                self.max_connections as u64,
                1,
                1000000,
            ),
            (
                "server.listen_backlog",
                u64::from(self.listen_backlog),
                1,
                65535,
            ),
            (
                "server.max_overflow_connections",
                self.max_overflow_connections as u64,
                1,
                100000,
            ),
            (
                "server.overflow_retry_after_seconds",
                self.overflow_retry_after_seconds,
                0,
                86400,
            ),
            (
                "server.overflow_timeout_seconds",
                self.overflow_timeout_seconds,
                1,
                60,
            ),
            (
                "server.max_header_bytes",
                self.max_header_bytes as u64,
                8192,
                1048576,
            ),
            (
                "server.http1_max_headers",
                self.http1_max_headers as u64,
                1,
                1000,
            ),
            (
                "server.http2_max_concurrent_streams",
                u64::from(self.http2_max_concurrent_streams),
                1,
                10000,
            ),
        ] {
            if !(minimum..=maximum).contains(&value) {
                problems.push(invalid(
                    field,
                    &format!("must be between {minimum} and {maximum}"),
                ));
            }
        }
        if let Some(Err(problem)) = self
            .rate_limit
            .as_ref()
            .map(|rate| rate.parse::<scafra_foundation::Rate>())
        {
            problems.push(invalid("server.rate_limit", &problem));
        }
        for proxy in &self.trusted_proxies {
            if let Err(problem) = proxy.parse::<scafra_foundation::Network>() {
                problems.push(invalid("server.trusted_proxies", &problem));
            }
        }
        problems.extend(self.cors.problem());
        problems.extend(self.versioning.problem());
        problems.extend(self.tls.problem());
        problems
    }

    fn validation_details(error: &Self::Error) -> Option<ValidationError> {
        Some(error.clone())
    }
}

/// Timing contract shared by managed HTTP draining and resource cleanup.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct ShutdownConfig {
    /// How long the application has to stop.
    pub grace_period_seconds: u64,
    /// Stop waiting for cooperative async work after the grace period.
    /// This cannot interrupt synchronous callbacks or undo external effects.
    pub force_after_grace: bool,
    /// Time between readiness turning `DOWN` and the listener closing. Gives a
    /// load balancer time to stop sending requests. Part of the grace period.
    pub readiness_delay_seconds: u64,
}

impl Default for ShutdownConfig {
    fn default() -> Self {
        Self {
            grace_period_seconds: 30,
            force_after_grace: true,
            readiness_delay_seconds: 0,
        }
    }
}

impl ShutdownConfig {
    /// The same as a value for the server.
    pub fn policy(&self) -> scafra_foundation::ShutdownPolicy {
        scafra_foundation::ShutdownPolicy::new(
            std::time::Duration::from_secs(self.grace_period_seconds),
            self.force_after_grace,
        )
    }
}

impl Config for ShutdownConfig {
    type Error = ValidationError;

    fn validate(&self) -> Result<(), Self::Error> {
        if !(1..=86400).contains(&self.grace_period_seconds) {
            return Err(invalid(
                "shutdown.grace_period_seconds",
                "must be between 1 and 86400 seconds",
            ));
        }
        if self.readiness_delay_seconds >= self.grace_period_seconds {
            return Err(invalid(
                "shutdown.readiness_delay_seconds",
                "must be less than shutdown.grace_period_seconds",
            ));
        }
        Ok(())
    }

    fn validation_details(error: &Self::Error) -> Option<ValidationError> {
        Some(error.clone())
    }
}

fn invalid(field: &'static str, message: &str) -> ValidationError {
    ValidationError {
        field,
        message: message.to_owned(),
    }
}

/// A value that breaks a rule.
#[derive(Debug, Clone, thiserror::Error)]
#[error("configuration validation failed for {field}: {message}")]
pub struct ValidationError {
    /// The key.
    pub field: &'static str,
    /// What is wrong, for people.
    pub message: String,
}

/// What is written to the log at the start.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct StartupConfig {
    /// Whether the name of the application is shown in large letters.
    #[serde(default = "default_true")]
    pub banner: bool,
    /// Whether the configuration is shown, without secrets.
    #[serde(default = "default_true")]
    pub show_config: bool,
    /// Whether a release build may start with a profile for development, such
    /// as `dev`, that only `scafra.profiles.active` in a file selected. Its
    /// settings, such as a bearer token for development, would be accepted.
    /// `false` stops startup; a profile chosen with `SCAFRA_PROFILE` starts
    /// with a warning either way.
    #[serde(default)]
    pub allow_development_profile_in_release: bool,
    /// Whether a profile without a file of its own, such as a misspelled
    /// `SCAFRA_PROFILE=prodution`, is reported at startup.
    #[serde(default = "default_true")]
    pub warn_missing_profile_file: bool,
    /// Which first arguments of a web program stop it, instead of starting
    /// the server. The others are left to the application, through
    /// `scafra::arguments()`.
    #[serde(default)]
    pub reject_unknown_commands: UnknownCommands,
    /// Whether variables that Kubernetes makes for a service, such as
    /// `SCAFRA_PORT=tcp://…` or `SCAFRA_SERVICE_HOST`, are left out instead of
    /// being reported as unknown settings. Read from the files, before the
    /// environment.
    #[serde(default = "default_true")]
    pub ignore_service_link_variables: bool,
}

/// Which first arguments of a web program that are no command stop it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum UnknownCommands {
    /// One that looks like a misspelled command, such as `migrere` or
    /// `Migrate` for `migrate`.
    #[default]
    Typos,
    /// Every one. Options, which start with `-`, are never checked.
    All,
    /// None: every argument is left to the application, also `--help`.
    None,
}

impl Default for StartupConfig {
    fn default() -> Self {
        Self {
            banner: true,
            show_config: true,
            allow_development_profile_in_release: false,
            warn_missing_profile_file: true,
            reject_unknown_commands: UnknownCommands::Typos,
            ignore_service_link_variables: true,
        }
    }
}

/// Generated API description.
#[cfg(feature = "openapi")]
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct OpenApiConfig {
    /// `null` publishes the description in debug builds only.
    pub enabled: Option<bool>,
    /// Where the document is.
    pub path: String,
    /// Where people read it.
    pub docs_path: String,
    /// The name of the API. Without it, the name of the application.
    pub title: Option<String>,
    /// The version of the API. Without it, that of the application.
    pub version: Option<String>,
    /// The version of the format: `3.1` or `3.2`. The latter also describes the
    /// events of `LiveEvents<T>`.
    pub spec: OpenApiSpec,
}

/// The version of the format of the API description.
#[cfg(feature = "openapi")]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub enum OpenApiSpec {
    /// What most programs read.
    #[default]
    #[serde(rename = "3.1")]
    V3_1,
    /// Also describes each event of a stream.
    #[serde(rename = "3.2")]
    V3_2,
}

/// `3.2` without quotes is a number in YAML.
#[cfg(feature = "openapi")]
impl<'de> serde::Deserialize<'de> for OpenApiSpec {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Version;

        impl serde::de::Visitor<'_> for Version {
            type Value = OpenApiSpec;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("`3.1` or `3.2`")
            }

            fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<Self::Value, E> {
                match text {
                    "3.1" => Ok(OpenApiSpec::V3_1),
                    "3.2" => Ok(OpenApiSpec::V3_2),
                    _ => Err(E::invalid_value(serde::de::Unexpected::Str(text), &self)),
                }
            }

            fn visit_f64<E: serde::de::Error>(self, number: f64) -> Result<Self::Value, E> {
                self.visit_str(&number.to_string())
            }
        }

        deserializer.deserialize_any(Version)
    }
}

#[cfg(all(feature = "openapi", feature = "schema"))]
impl schemars::JsonSchema for OpenApiSpec {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "OpenApiSpec".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({"enum": [3.1, 3.2, "3.1", "3.2"]})
    }
}

#[cfg(feature = "openapi")]
impl Default for OpenApiConfig {
    fn default() -> Self {
        Self {
            enabled: None,
            path: "/openapi.json".to_owned(),
            docs_path: "/docs".to_owned(),
            title: None,
            version: None,
            spec: OpenApiSpec::default(),
        }
    }
}

#[cfg(feature = "openapi")]
impl OpenApiConfig {
    /// Whether the document is there with this profile.
    pub fn is_enabled(&self) -> bool {
        self.enabled.unwrap_or(cfg!(debug_assertions))
    }

    fn problem(&self) -> Option<ValidationError> {
        for (field, path) in [
            ("openapi.path", &self.path),
            ("openapi.docs_path", &self.docs_path),
        ] {
            if !path.starts_with('/') || path.len() < 2 || path.contains(['{', '}', '*', '?', '#'])
            {
                return Some(invalid(field, "must be a non-root static absolute path"));
            }
        }
        (self.path == self.docs_path)
            .then(|| invalid("openapi.docs_path", "must differ from openapi.path"))
    }
}

/// Connection to the application database.
#[cfg(feature = "data")]
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct DataConfig {
    /// For example `postgres://user:password@localhost/app`,
    /// `mysql://user:password@localhost/app` or `sqlite://data/app.db`.
    pub url: Option<scafra_foundation::Secret>,
    /// How many connections there are at most.
    pub max_connections: u32,
    /// How many connections are kept open.
    pub min_connections: u32,
    /// How long to wait for a connection.
    pub acquire_timeout_seconds: u64,
    /// How long a connection may do nothing before it is closed.
    pub idle_timeout_seconds: u64,
    /// How long a connection is used before a new one is made.
    pub max_lifetime_seconds: u64,
    /// `true` runs pending migrations at startup. `false` stops startup when
    /// migrations are pending. `null` runs them in debug builds only.
    pub migrate: Option<bool>,
    /// Starts a database in a container when `url` is not set. Debug builds
    /// only, and never in a profile for production.
    pub dev_service: bool,
    /// A copy of the database, for `#[transactional(read_only)]`.
    pub replica_url: Option<scafra_foundation::Secret>,
    /// How the rows of the customers are kept apart.
    pub tenants: TenantsConfig,
    /// Further databases by name. `Databases` opens them.
    pub databases: std::collections::BTreeMap<String, DatabaseConfig>,
    /// Whether the log of a failed statement has the text of the database,
    /// such as `relation "orders" does not exist`. The text can hold values
    /// from a statement or a row. It is never part of an answer to a client.
    /// `null` has it in debug builds only.
    pub log_error_detail: Option<bool>,
}

/// Customers that share the application.
#[cfg(feature = "data")]
#[derive(Debug, Clone, Default, serde::Deserialize, serde::Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct TenantsConfig {
    /// How the tenants are kept apart.
    pub mode: TenantMode,
    /// Who says which customer a request belongs to. Nobody, when it is not
    /// set, and then `Tenant::scope` is the only way.
    pub from: Option<TenantSource>,
    /// With `from: header`: the name of the header, such as `X-Tenant`. Use it
    /// only behind a gateway that sets the header itself.
    pub header: String,
    /// With `from: subdomain`: `example.com` makes `acme.example.com` the
    /// address of `acme`.
    pub domain: String,
    /// With `mode: database`: the address, with `{tenant}` in the place of the
    /// name.
    pub url: Option<scafra_foundation::Secret>,
    /// With `mode: database`: the most connections for each customer.
    pub max_connections: Option<u32>,
}

/// Where the rows of a customer are.
#[cfg(feature = "data")]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum TenantMode {
    /// In the same tables, with a column that has `#[tenant]`.
    #[default]
    Row,
    /// In a schema with the name of the customer. PostgreSQL only.
    Schema,
    /// In a database of its own.
    Database,
}

/// Who names the customer of a request.
#[cfg(feature = "data")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum TenantSource {
    /// The signed-in user: `CurrentUser::with_tenant`, or the claim `tenant` of
    /// a token.
    User,
    /// A header.
    Header,
    /// The first part of the host name.
    Subdomain,
}

#[cfg(feature = "data")]
impl TenantsConfig {
    fn problem(&self) -> Option<ValidationError> {
        match self.from {
            Some(TenantSource::Header) if self.header.is_empty() => {
                return Some(invalid(
                    "data.tenants.header",
                    "must name the header, such as X-Tenant",
                ));
            }
            Some(TenantSource::Subdomain) if self.domain.is_empty() => {
                return Some(invalid(
                    "data.tenants.domain",
                    "must be the domain, such as example.com",
                ));
            }
            _ => {}
        }
        if self.max_connections == Some(0) {
            return Some(invalid("data.tenants.max_connections", "must be from 1"));
        }
        (self.mode == TenantMode::Database
            && !self
                .url
                .as_ref()
                .is_some_and(|url| url.expose().contains("{tenant}")))
        .then(|| {
            invalid(
                "data.tenants.url",
                "must have {tenant} in the place of the name",
            )
        })
    }
}

/// One further database, for example `data.databases.reporting.url`.
#[cfg(feature = "data")]
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct DatabaseConfig {
    /// Where the database is, with user and password.
    pub url: Option<scafra_foundation::Secret>,
    /// How many connections there are at most.
    pub max_connections: u32,
    /// How many connections are kept open.
    pub min_connections: u32,
    /// How long to wait for a connection.
    pub acquire_timeout_seconds: u64,
    /// How long a connection may do nothing before it is closed.
    pub idle_timeout_seconds: u64,
    /// How long a connection is used before a new one is made.
    pub max_lifetime_seconds: u64,
}

#[cfg(feature = "data")]
impl Default for DatabaseConfig {
    fn default() -> Self {
        DataConfig::default().main()
    }
}

#[cfg(feature = "data")]
impl Default for DataConfig {
    fn default() -> Self {
        Self {
            url: None,
            max_connections: 10,
            min_connections: 0,
            acquire_timeout_seconds: 5,
            idle_timeout_seconds: 600,
            max_lifetime_seconds: 1800,
            migrate: None,
            dev_service: true,
            replica_url: None,
            tenants: TenantsConfig::default(),
            databases: std::collections::BTreeMap::new(),
            log_error_detail: None,
        }
    }
}

#[cfg(feature = "data")]
impl DataConfig {
    /// Whether migrations run when the application starts, with this profile.
    pub fn migrates_at_startup(&self) -> bool {
        self.migrate.unwrap_or(cfg!(debug_assertions))
    }

    /// Whether the log of a failed statement has the text of the database.
    pub fn logs_error_detail(&self) -> bool {
        self.log_error_detail.unwrap_or(cfg!(debug_assertions))
    }

    /// The settings of the database that has no name.
    pub fn main(&self) -> DatabaseConfig {
        DatabaseConfig {
            url: self.url.clone(),
            max_connections: self.max_connections,
            min_connections: self.min_connections,
            acquire_timeout_seconds: self.acquire_timeout_seconds,
            idle_timeout_seconds: self.idle_timeout_seconds,
            max_lifetime_seconds: self.max_lifetime_seconds,
        }
    }

    fn problem(&self) -> Option<ValidationError> {
        if let Some(problem) = self.main().problem() {
            return Some(problem);
        }
        if let Some(problem) = self.tenants.problem() {
            return Some(problem);
        }
        self.databases
            .values()
            .any(|database| database.problem().is_some())
            .then(|| {
                invalid(
                    "data.databases",
                    "each database has limits like those of `data`",
                )
            })
    }
}

#[cfg(feature = "data")]
impl DatabaseConfig {
    fn problem(&self) -> Option<ValidationError> {
        if !(1..=10_000).contains(&self.max_connections) {
            return Some(invalid(
                "data.max_connections",
                "must be between 1 and 10000",
            ));
        }
        if self.min_connections > self.max_connections {
            return Some(invalid(
                "data.min_connections",
                "must not exceed data.max_connections",
            ));
        }
        for (field, value) in [
            ("data.acquire_timeout_seconds", self.acquire_timeout_seconds),
            ("data.idle_timeout_seconds", self.idle_timeout_seconds),
            ("data.max_lifetime_seconds", self.max_lifetime_seconds),
        ] {
            if !(1..=86_400).contains(&value) {
                return Some(invalid(field, "must be between 1 and 86400 seconds"));
            }
        }
        None
    }
}

/// Configuration reserved for the optional `scafra-bootui` dependency.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct BootUiConfig {
    /// Whether the console is there.
    #[serde(default)]
    pub enabled: bool,
    /// The address to listen on.
    #[serde(default = "default_bootui_host")]
    pub host: String,
    /// The port to listen on.
    #[serde(default = "default_bootui_port")]
    pub port: u16,
    /// Where the console is.
    #[serde(default = "default_bootui_path")]
    pub path: String,
    /// Whether only this computer can reach it.
    #[serde(default = "default_true")]
    pub local_only: bool,
}

impl Default for BootUiConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            host: default_bootui_host(),
            port: default_bootui_port(),
            path: default_bootui_path(),
            local_only: true,
        }
    }
}

impl Config for BootUiConfig {
    type Error = ValidationError;

    fn validate(&self) -> Result<(), Self::Error> {
        if self.port == 0 {
            return Err(invalid("bootui.port", "must be greater than zero"));
        }
        self.validate_path()?;
        if self.enabled {
            let ip = self
                .host
                .parse::<std::net::IpAddr>()
                .map_err(|_| invalid("bootui.host", "must be an IPv4 or IPv6 address literal"))?;
            if self.local_only && !ip.is_loopback() {
                return Err(invalid(
                    "bootui.host",
                    "must be loopback when local_only is true",
                ));
            }
        }
        Ok(())
    }

    fn validation_details(error: &Self::Error) -> Option<ValidationError> {
        Some(error.clone())
    }
}

impl BootUiConfig {
    /// Dashboard mounts are static non-root absolute paths, never Axum patterns.
    pub fn validate_path(&self) -> Result<(), ValidationError> {
        let path = self.path.trim_end_matches('/');
        if path.is_empty()
            || !path.starts_with('/')
            || path.chars().any(|character| {
                character.is_control()
                    || matches!(character, '{' | '}' | '*' | ':' | '?' | '#' | '\\')
            })
        {
            return Err(invalid(
                "bootui.path",
                "must be a non-root static absolute path",
            ));
        }
        Ok(())
    }
}

/// Every section of the configuration that belongs to Scafra.
#[derive(Debug, Clone, Default, serde::Deserialize, serde::Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ScafraConfig {
    /// The section `server`.
    #[serde(default)]
    pub server: ServerConfig,
    /// The section `shutdown`.
    #[serde(default)]
    pub shutdown: ShutdownConfig,
    /// The section `logging`.
    #[serde(default)]
    pub logging: LoggingConfig,
    /// The section `actuator`.
    #[cfg(feature = "actuator")]
    #[serde(default)]
    pub actuator: ActuatorConfig,
    /// The section `startup`.
    #[serde(default)]
    pub startup: StartupConfig,
    /// The section `scheduler`.
    #[cfg(feature = "scheduler")]
    #[serde(default)]
    pub scheduler: SchedulerConfig,
    /// The section `security`.
    #[cfg(feature = "security")]
    #[serde(default)]
    pub security: SecurityConfig,
    /// The section `bootui`.
    #[cfg(feature = "bootui")]
    #[serde(default)]
    pub bootui: BootUiConfig,
    /// The section `openapi`.
    #[cfg(feature = "openapi")]
    #[serde(default)]
    pub openapi: OpenApiConfig,
    /// The section `data`.
    #[cfg(feature = "data")]
    #[serde(default)]
    pub data: DataConfig,
}

impl Config for ScafraConfig {
    type Error = ValidationError;

    const FRAMEWORK_CONFIGURATION: bool = true;

    fn validate(&self) -> Result<(), Self::Error> {
        self.validation_problems()
            .into_iter()
            .next()
            .map_or(Ok(()), Err)
    }

    /// Every section reports its own problems, so one restart is enough.
    #[allow(clippy::vec_init_then_push)]
    fn validation_problems(&self) -> Vec<ValidationError> {
        let mut problems = self.server.validation_problems();
        problems.extend(self.shutdown.validate().err());
        #[cfg(feature = "security")]
        if !self.security.certificates.is_empty() && self.server.tls.client_ca.is_none() {
            problems.push(invalid(
                "security.certificates",
                "needs `server.tls.client_ca`, because nobody is asked for a certificate without it",
            ));
        }
        #[cfg(feature = "scheduler")]
        if let Err(error) = self.scheduler.validate() {
            let (field, message) = match error {
                scafra_scheduler::SchedulerConfigError::UnknownTask => (
                    "scheduler.tasks",
                    "contains a task that is not registered".to_owned(),
                ),
                scafra_scheduler::SchedulerConfigError::ZeroInterval => (
                    "scheduler.tasks.interval_ms",
                    "must be greater than zero milliseconds".to_owned(),
                ),
                scafra_scheduler::SchedulerConfigError::IntervalTooLarge => (
                    "scheduler.tasks.interval_ms",
                    "must not exceed one year".to_owned(),
                ),
                scafra_scheduler::SchedulerConfigError::InvalidRegistration => (
                    "scheduler",
                    "contains a task registration with an invalid name or interval".to_owned(),
                ),
                scafra_scheduler::SchedulerConfigError::DuplicateRegistration => (
                    "scheduler",
                    "contains duplicate task registrations".to_owned(),
                ),
                error => ("scheduler", error.to_string()),
            };
            problems.push(ValidationError { field, message });
        }
        #[cfg(feature = "actuator")]
        if let Err(error) = self.actuator.validate() {
            let (field, message) = match error {
                scafra_actuator::HealthRegistryError::InvalidSecurityConfiguration => (
                    "actuator.security.bearer_token",
                    "must be a non-blank bearer token when actuator security is enabled",
                ),
                scafra_actuator::HealthRegistryError::InvalidEndpointSelection => (
                    "actuator.endpoints",
                    "must contain only supported endpoint names",
                ),
                _ => (
                    "actuator.health.check_timeout_ms",
                    "must be between 1 and 300000 milliseconds",
                ),
            };
            problems.push(invalid(field, message));
        }
        #[cfg(feature = "security")]
        if let Err(reason) = self.security.validate() {
            problems.push(security_validation_error(reason));
        }
        #[cfg(feature = "bootui")]
        {
            problems.extend(self.bootui.validate().err());
            if self.bootui.enabled && !self.bootui.local_only {
                #[cfg(feature = "security")]
                let authenticated = self.security.enabled;
                #[cfg(not(feature = "security"))]
                let authenticated = false;
                if !authenticated {
                    problems.push(invalid(
                        "bootui.local_only",
                        "false requires enabled security with valid credentials",
                    ));
                }
            }
        }
        #[cfg(feature = "openapi")]
        problems.extend(self.openapi.problem());
        #[cfg(feature = "data")]
        problems.extend(self.data.problem());
        problems
    }

    fn validation_details(error: &Self::Error) -> Option<ValidationError> {
        Some(error.clone())
    }
}

#[cfg(feature = "security")]
fn security_validation_error(reason: &'static str) -> ValidationError {
    let (field, message) = match reason {
        "basic authentication requires both username and password" => (
            "security.basic", "requires both username and password",
        ),
        "JWT configuration requires the `jwt` feature" => {
            ("security.jwt", "requires the jwt Cargo feature")
        }
        "remote JWT configuration requires the `jwks` feature" => {
            ("security.jwt", "requires the jwks Cargo feature")
        }
        "JWT leeway_seconds must be between 0 and 300 seconds" => (
            "security.jwt.leeway_seconds", "must be between 0 and 300 seconds",
        ),
        "JWT cache_ttl_seconds must be between 1 and 86400 seconds" => (
            "security.jwt.cache_ttl_seconds", "must be between 1 and 86400 seconds",
        ),
        "JWT refresh_cooldown_seconds must be between 1 and 3600 seconds and not exceed cache_ttl_seconds" => (
            "security.jwt.refresh_cooldown_seconds", "must be between 1 and 3600 seconds and not exceed cache_ttl_seconds",
        ),
        "JWT connect_timeout_ms must be between 1 and 300000 milliseconds" => (
            "security.jwt.connect_timeout_ms", "must be between 1 and 300000 milliseconds",
        ),
        "JWT request_timeout_ms must be between 1 and 300000 milliseconds and not be less than connect_timeout_ms" => (
            "security.jwt.request_timeout_ms", "must be between 1 and 300000 milliseconds and not be less than connect_timeout_ms",
        ),
        "JWT remember must be between 0 and 100000 tokens" => (
            "security.jwt.remember", "must be between 0 and 100000 tokens",
        ),
        "the bearer token must not be empty or whitespace-only" => (
            "security.bearer_token",
            "must not be empty or whitespace-only",
        ),
        "JWT requires secret, issuer_uri, or jwk_set_uri" => (
            "security.jwt.issuer_uri",
            "is missing; set security.jwt.issuer_uri, or security.jwt.jwk_set_uri or security.jwt.secret",
        ),
        "the JWT secret must not be empty" => (
            "security.jwt.secret",
            "must not be empty or whitespace-only",
        ),
        "JWT secret cannot be combined with remote JWKS configuration" => (
            "security.jwt",
            "secret cannot be combined with remote JWKS configuration",
        ),
        "JWT issuer_uri must be a valid HTTP(S) URL" => {
            ("security.jwt.issuer_uri", "must be a valid HTTP(S) URL")
        }
        "JWT jwk_set_uri must be a valid HTTP(S) URL" => {
            ("security.jwt.jwk_set_uri", "must be a valid HTTP(S) URL")
        }
        "JWT required_scopes must not contain empty or whitespace-only values" => (
            "security.jwt.required_scopes",
            "must not contain empty or whitespace-only values",
        ),
        "JWT audiences must not contain empty or whitespace-only values" => (
            "security.jwt.audiences",
            "must not contain empty or whitespace-only values",
        ),
        "a bearer token or complete basic credentials are required" => (
            "security",
            "credentials must be configured when security is enabled",
        ),
        // These begin with the rest of the key.
        reason => ("security", reason),
    };
    ValidationError {
        field,
        message: message.to_owned(),
    }
}

fn default_host() -> String {
    "127.0.0.1".to_owned()
}

fn default_port() -> u16 {
    8080
}

fn default_true() -> bool {
    true
}

fn default_bootui_host() -> String {
    "127.0.0.1".to_owned()
}

fn default_bootui_port() -> u16 {
    8091
}

fn default_bootui_path() -> String {
    "/bootui".to_owned()
}
