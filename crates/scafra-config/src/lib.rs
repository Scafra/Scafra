//! Typed configuration primitives.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod errors;
mod extensions;
pub mod imports;
mod live;
mod merge;
mod models;
mod schema;
mod sources;

pub use errors::{ConfigError, ConfigProblem};
#[doc(hidden)]
pub use extensions::ConfiguredExtensionRegistration;
pub use imports::ConfigImport;
pub use inventory;
pub use live::LiveSettings;
#[doc(hidden)]
pub use live::{Apply, Written};
#[cfg(feature = "openapi")]
pub use models::OpenApiConfig;
#[cfg(feature = "openapi")]
pub use models::OpenApiSpec;
pub use models::{
    day_in_seconds, BootUiConfig, ClientCertificates, CorsConfig, DeprecatedVersion, ErrorFormat,
    LoginExpiry, ScafraConfig, ServerConfig, ShutdownConfig, StartupConfig, TlsConfig,
    UnknownCommands, ValidationError, VersionSource, VersioningConfig,
};
#[cfg(feature = "data")]
pub use models::{DataConfig, DatabaseConfig, TenantMode, TenantSource, TenantsConfig};
pub use scafra_foundation::{BacktraceMode, LogFormat, LogLevel, LoggingConfig, Secret};
#[cfg(feature = "scheduler")]
pub use scafra_scheduler::{SchedulerConfig, SchedulerConfigError};
#[cfg(feature = "security")]
pub use scafra_security::{JwtConfig, SecurityConfig};
#[cfg(feature = "schema")]
pub use schema::complete_schema;
pub use schema::{application_schema, closest, UnknownKey};
#[doc(hidden)]
pub use schema::{ConfigField, ConfigNamespace, DefaultsOf, NoDefaults};
pub use sources::{
    load_yaml, Config, ConfigCapabilities, ConfigLoader, ConfigProperties, ExplainedValue,
    Properties, Settings,
};

#[cfg(test)]
pub(crate) use merge::validate_profile;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_defaults_are_local_and_predictable() {
        let config = ServerConfig::default();
        assert_eq!(config.host, "127.0.0.1");
        assert_eq!(config.port, 8080);
    }

    #[test]
    fn profile_validation_rejects_path_components_without_echoing_them() {
        for profile in ["", ".", "..", "../secret", r"nested\secret"] {
            let error = validate_profile(Some(profile)).expect_err("profile should be rejected");
            assert_eq!(error.to_string(), "invalid configuration profile");
            if !profile.is_empty() {
                assert!(!error.to_string().contains(profile));
            }
        }
    }
}

/// Declares a section that the application reads without `#[derive(Config)]`,
/// so that its keys are not reported as unknown.
///
/// ```
/// scafra_config::config_section!("tenants");
/// ```
#[macro_export]
macro_rules! config_section {
    ($($prefix:literal),+ $(,)?) => {$(
        $crate::__private::inventory::submit! {
            $crate::ConfigNamespace::undescribed($prefix)
        }
    )+};
}
/// Declares one key that is read by a condition.
#[doc(hidden)]
#[macro_export]
macro_rules! __config_key {
    ($prefix:literal, $name:literal) => {
        $crate::__private::inventory::submit! {
            $crate::ConfigNamespace {
                prefix: $prefix,
                fields: &[$crate::ConfigField {
                    name: $name,
                    documentation: "Selects a component.",
                    kind: "",
                    required: false,
                }],
                open: false,
                defaults: || None,
            }
        }
    };
}
#[doc(hidden)]
pub mod __private {
    pub use inventory;
}
