//! What the generated code knows about a program, and the answers it gives to
//! the `scafra` command without starting.

use scafra_config::{ConfigError, ConfigLoader};
use scafra_core::GraphExplanation;
use scafra_foundation::AppInfo;
use serde_json::{json, Value};

use crate::context::{GraphContext, MigrationFiles};

/// One route, as `scafra routes` shows it.
#[cfg(feature = "web")]
pub type Route = crate::web::RouteMetadata;
/// Without a web server there are none.
#[cfg(not(feature = "web"))]
pub type Route = ();

/// What libraries say about the application.
fn documents(context: &GraphContext) -> Value {
    #[cfg(feature = "worker")]
    return crate::extension::documents(context);
    #[cfg(not(feature = "worker"))]
    {
        let _ = context;
        Value::Null
    }
}

/// Written by `#[scafra::main]`.
pub struct Program {
    /// Which application it is.
    pub info: AppInfo,
    /// Where its `Cargo.toml` was when it was built.
    pub manifest_dir: &'static str,
    /// The migrations that are built into the program.
    pub migrations: MigrationFiles,
    /// The components and why they were chosen.
    pub explanation: &'static GraphExplanation,
    /// Loads every `Settings<T>` and returns all problems.
    pub check: fn(&GraphContext) -> Vec<ConfigError>,
    /// Every route.
    pub routes: fn() -> Vec<Route>,
}

impl Program {
    /// Everything `scafra explain`, `scafra config` and `scafra openapi` need.
    pub fn describe(&self, context: &GraphContext) -> Value {
        json!({
            "name": self.info.name,
            "version": self.info.version,
            "graph": self.graph(context),
            "configuration": configuration(context.loader()),
            "configSchema": scafra_config::application_schema(),
            "routes": self.route_list(context),
            "openapi": self.openapi(context),
            "documents": documents(context),
        })
    }

    pub(crate) fn graph(&self, context: &GraphContext) -> Value {
        let components = self.explanation.components.iter().map(|component| {
            let condition = component.condition.map(|condition| {
                json!({
                    "text": condition.text,
                    "met": context.condition(condition.key, condition.expected, condition.negated),
                    "value": context.loader().lookup(condition.key).ok().flatten(),
                })
            });
            let dependencies = component.dependencies.iter().map(|dependency| {
                json!({
                    "wanted": dependency.wanted,
                    "providers": dependency.providers,
                    "reason": dependency.reason,
                })
            });
            json!({
                "output": component.output,
                "kind": format!("{:?}", component.kind),
                "provider": component.provider,
                "source": component.source,
                "scope": component.scope,
                "default": component.is_default,
                "condition": condition,
                "dependencies": dependencies.collect::<Vec<_>>(),
            })
        });
        let left_out = self
            .explanation
            .left_out
            .iter()
            .map(|(provider, reason)| json!({"provider": provider, "reason": reason}));
        let modules = self.explanation.modules.iter().map(|module| {
            let uses = module
                .uses
                .iter()
                .map(|(name, source)| json!({"name": name, "source": source}));
            json!({
                "name": module.name,
                "source": module.source,
                "uses": uses.collect::<Vec<_>>(),
            })
        });
        json!({
            "components": components.collect::<Vec<_>>(),
            "leftOut": left_out.collect::<Vec<_>>(),
            "modules": modules.collect::<Vec<_>>(),
            "moduleCycle": self.explanation.module_cycle(),
        })
    }

    /// The components that the configuration selects or leaves out.
    #[cfg(feature = "worker")]
    pub(crate) fn conditions(&self, context: &GraphContext) -> Value {
        let conditions = self.explanation.components.iter().filter_map(|component| {
            let condition = component.condition?;
            Some(json!({
                "component": component.provider,
                "output": component.output,
                "condition": condition.text,
                "met": context.condition(condition.key, condition.expected, condition.negated),
            }))
        });
        conditions.collect()
    }

    #[cfg(feature = "web")]
    pub(crate) fn route_list(&self, context: &GraphContext) -> Value {
        let everywhere = context
            .config()
            .ok()
            .and_then(application_security)
            .unwrap_or(false);
        crate::web::describe_access(&(self.routes)(), everywhere)
            .into_iter()
            .map(|(route, access)| {
                json!({
                    "method": route.method,
                    "path": crate::web::join_paths(route.prefix, route.path),
                    "handler": route.controller,
                    "access": access,
                })
            })
            .collect()
    }

    #[cfg(not(feature = "web"))]
    pub(crate) fn route_list(&self, _context: &GraphContext) -> Value {
        json!([])
    }

    /// Has what every version of a route can answer.
    #[cfg(all(feature = "openapi", feature = "test"))]
    pub(crate) fn contract(&self, context: &GraphContext) -> Value {
        let info = context.document_info(self.info.name, self.info.version);
        let versioning = context
            .config()
            .map(crate::startup::versioning)
            .unwrap_or_default();
        crate::web::describe_versions(&info, &(self.routes)(), &versioning)
    }

    #[cfg(feature = "openapi")]
    fn openapi(&self, context: &GraphContext) -> Value {
        let info = context.document_info(self.info.name, self.info.version);
        let versioning = context
            .config()
            .map(crate::startup::versioning)
            .unwrap_or_default();
        crate::web::describe_routes(&info, &(self.routes)(), &versioning)
    }

    #[cfg(not(feature = "openapi"))]
    fn openapi(&self, _context: &GraphContext) -> Value {
        Value::Null
    }

    /// Logs which components the configuration selected.
    pub fn log_conditions(&self, context: &GraphContext) {
        for component in self.explanation.components {
            let Some(condition) = component.condition else {
                continue;
            };
            let met = context.condition(condition.key, condition.expected, condition.negated);
            tracing::info!(
                component = component.provider,
                condition = condition.text,
                selected = met,
                "component selected by configuration"
            );
        }
    }
}

#[cfg(all(feature = "web", feature = "security"))]
fn application_security(config: &scafra_config::ScafraConfig) -> Option<bool> {
    Some(config.security.enabled)
}

#[cfg(all(feature = "web", not(feature = "security")))]
fn application_security(_config: &scafra_config::ScafraConfig) -> Option<bool> {
    None
}

/// Every setting with its value and where it comes from.
pub(crate) fn configuration(loader: &ConfigLoader) -> Value {
    match loader.explain() {
        Ok(values) => values
            .into_iter()
            .map(|value| json!({"key": value.key, "value": value.value, "source": value.source}))
            .collect(),
        Err(error) => json!({"error": error.report()}),
    }
}
