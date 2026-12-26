use serde::{Deserialize, Serialize};
use std::fmt;

/// Selects which built-in operational endpoint groups are installed.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum EndpointSelection {
    /// A YAML list such as `['health', 'info']`.
    Names(Vec<String>),
    /// A properties-friendly value such as `health,info` or `*`.
    Pattern(String),
}

impl Default for EndpointSelection {
    fn default() -> Self {
        Self::Names(Vec::new())
    }
}

/// Controls which Scafra actuator endpoint groups are installed.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ActuatorConfig {
    /// `health`, `live`, `ready`, `info`, `metrics`, reports such as
    /// `components`, `conditions`, `configuration`, `startup`, `routes`, `loggers`,
    /// `migrations` and `jobs`, or `*` for all.
    #[serde(default)]
    pub endpoints: EndpointSelection,
    /// What `/health` checks.
    #[serde(default)]
    pub health: HealthConfig,
    /// Who may use the endpoints.
    #[serde(default)]
    pub security: ActuatorSecurity,
    /// Serves the endpoints on a port of their own, which can stay inside a
    /// private network. Otherwise they are on the port of the application.
    #[serde(default)]
    pub port: Option<u16>,
    /// The address for `port`. The one of the server unless you give another.
    #[serde(default)]
    pub host: Option<String>,
    /// Users with this role can read the reports and use their actions on the
    /// port of the application.
    #[serde(default = "default_role")]
    pub role: String,
}

fn default_role() -> String {
    "admin".to_owned()
}

/// Reports that applications have when they use the part that makes them.
const REPORTS: [&str; 9] = [
    "startup",
    "components",
    "conditions",
    "configuration",
    "routes",
    "loggers",
    "migrations",
    "jobs",
    "caches",
];

impl Default for ActuatorConfig {
    fn default() -> Self {
        Self {
            endpoints: EndpointSelection::default(),
            health: HealthConfig::default(),
            security: ActuatorSecurity::default(),
            port: None,
            host: None,
            role: default_role(),
        }
    }
}

/// Controls how registered health checks are evaluated.
///
/// An empty `checks` list selects every check in the router's registry. A
/// `*` entry also selects every check. Unknown selected names are rejected by
/// graph-scoped router construction and [`crate::try_router`]; the legacy
/// [`crate::router`] reports `DOWN` for an unknown selection. Each selected
/// check runs sequentially and receives its own timeout.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct HealthConfig {
    /// The names of the checks to run. Without any, all of them run.
    #[serde(default)]
    pub checks: Vec<String>,
    /// Maximum time allowed for each check, in milliseconds. Defaults to 1000;
    /// supported values are 1 through 300000, inclusive.
    #[serde(default = "default_check_timeout_ms")]
    pub check_timeout_ms: u64,
}

fn default_check_timeout_ms() -> u64 {
    1000
}

impl Default for HealthConfig {
    fn default() -> Self {
        Self {
            checks: Vec::new(),
            check_timeout_ms: default_check_timeout_ms(),
        }
    }
}

impl HealthConfig {
    /// Rejects zero and excessively long per-check deadlines before serving.
    pub fn validate(&self) -> Result<(), crate::HealthRegistryError> {
        if !(1..=300000).contains(&self.check_timeout_ms) {
            return Err(crate::HealthRegistryError::InvalidTimeout);
        }
        Ok(())
    }
}

/// Optional bearer-token protection for actuator endpoints.
#[derive(Clone, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ActuatorSecurity {
    /// Whether a caller must have the token.
    #[serde(default)]
    pub enabled: bool,
    /// The token that a caller sends as `Authorization: Bearer`.
    #[serde(default, skip_serializing)]
    pub bearer_token: Option<String>,
}

impl fmt::Debug for ActuatorSecurity {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ActuatorSecurity")
            .field("enabled", &self.enabled)
            .field("bearer_token_configured", &self.bearer_token.is_some())
            .finish()
    }
}

impl ActuatorConfig {
    /// Validates endpoint names and the per-check deadline before installation.
    /// Credentials and invalid configured names are omitted from diagnostics.
    pub fn validate(&self) -> Result<(), crate::HealthRegistryError> {
        self.health.validate()?;
        if self.security.enabled
            && self
                .security
                .bearer_token
                .as_deref()
                .is_none_or(|token| token.trim().is_empty())
        {
            return Err(crate::HealthRegistryError::InvalidSecurityConfiguration);
        }
        // Extensions bring reports of their own, so the names themselves are
        // checked when the application is put together.
        let written = |name: &str| {
            name == "*"
                || !name.is_empty()
                    && name
                        .bytes()
                        .all(|byte| byte.is_ascii_lowercase() || matches!(byte, b'-' | b'0'..=b'9'))
        };
        self.names_are(written)
    }

    /// Whether every selected endpoint exists. `reports` are the names that
    /// the application adds.
    pub(crate) fn validate_names(
        &self,
        reports: &[scafra_foundation::report::Report],
    ) -> Result<(), crate::HealthRegistryError> {
        self.names_are(|name| {
            matches!(name, "*" | "health" | "live" | "ready" | "info" | "metrics")
                || REPORTS.contains(&name)
                || reports.iter().any(|report| report.name() == name)
        })
    }

    fn names_are(&self, valid: impl Fn(&str) -> bool) -> Result<(), crate::HealthRegistryError> {
        let valid = match &self.endpoints {
            EndpointSelection::Names(names) => names.iter().all(|name| valid(name)),
            EndpointSelection::Pattern(pattern) => {
                pattern.is_empty() || pattern.split(',').all(|name| valid(name.trim()))
            }
        };
        if valid {
            Ok(())
        } else {
            Err(crate::HealthRegistryError::InvalidEndpointSelection)
        }
    }

    /// Enables every actuator endpoint group.
    pub fn all() -> Self {
        Self {
            endpoints: EndpointSelection::Pattern("*".to_owned()),
            ..Self::default()
        }
    }

    /// Whether this endpoint answers.
    pub fn is_enabled(&self, endpoint: &str) -> bool {
        match &self.endpoints {
            EndpointSelection::Names(names) => {
                names.iter().any(|name| name == "*" || name == endpoint)
            }
            EndpointSelection::Pattern(pattern) => pattern
                .split(',')
                .map(str::trim)
                .any(|name| name == "*" || name == endpoint),
        }
    }

    /// Returns the enabled endpoint groups in stable display order.
    pub fn enabled_endpoints(&self) -> Vec<&'static str> {
        ["health", "live", "ready", "info", "metrics"]
            .into_iter()
            .filter(|endpoint| self.is_enabled(endpoint))
            .collect()
    }
}
