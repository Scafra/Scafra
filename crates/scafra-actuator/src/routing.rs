use crate::{
    config::ActuatorConfig,
    handlers,
    registry::{HealthRegistry, HealthRegistryError},
};
use axum::{
    extract::Extension,
    http::Extensions,
    routing::{get, post},
    Router,
};
use scafra_foundation::AppRuntime;
use std::sync::Arc;

/// Whether the user of a request has a role.
pub type HasRole = fn(&Extensions, &str) -> bool;

/// Who may read the reports without the token in `actuator.security`.
#[derive(Debug, Clone, Copy)]
pub enum Trust {
    /// Users with the role in `actuator.role`.
    Role(HasRole),
    /// Everybody who can reach the port. Actions still need the token.
    Network,
}

pub(crate) struct ActuatorState {
    pub(crate) config: ActuatorConfig,
    pub(crate) health_registry: HealthRegistry,
    pub(crate) health_selection_valid: bool,
    pub(crate) runtime: Option<Arc<AppRuntime>>,
    pub(crate) trust: Option<Trust>,
}

/// Adds built-in operational routes using legacy process-wide registrations.
///
/// This infallible signature is retained for compatibility. Unknown configured
/// names produce a router whose health and readiness endpoints return `DOWN`.
/// Application startup should use [`try_router`] so configuration errors are
/// reported before serving. New applications should prefer one
/// [`HealthRegistry`] per graph and [`router_with_health_registry`].
pub fn router(config: &ActuatorConfig) -> Router {
    let registry = HealthRegistry::from_legacy_registrations();
    let valid = config.validate().is_ok() && registry.validate(&config.health).is_ok();
    if !valid {
        tracing::error!("invalid actuator health configuration");
    }
    build_router(config, registry, valid, None, None)
}

/// Adds built-in operational routes and rejects unknown configured check
/// names before returning the router.
///
/// Use this constructor at application startup when checks were registered
/// with [`crate::register_health_check!`]. The standard Scafra web builder and
/// generated application graph use this fallible path. [`router`] remains
/// available for source compatibility and fails closed at request time.
pub fn try_router(config: &ActuatorConfig) -> Result<Router, HealthRegistryError> {
    config.validate()?;
    let registry = HealthRegistry::from_legacy_registrations();
    config.validate_names(&[])?;
    registry.validate(&config.health)?;
    Ok(build_router(config, registry, true, None, None))
}

/// Adds built-in operational routes backed by one application-owned registry.
///
/// The registry is validated and moved into the router before it is returned.
/// Build a separate registry for every graph. A check may capture graph-owned
/// state, and the router retains the registry for its serving lifetime.
pub fn router_with_health_registry(
    config: &ActuatorConfig,
    registry: HealthRegistry,
) -> Result<Router, HealthRegistryError> {
    config.validate()?;
    config.validate_names(&[])?;
    registry.validate(&config.health)?;
    Ok(build_router(config, registry, true, None, None))
}

/// Adds built-in operational routes for a running application: its registered
/// health checks, its readiness state, its measurements and its reports.
pub fn router_with_runtime(
    config: &ActuatorConfig,
    runtime: Arc<AppRuntime>,
    trust: Trust,
) -> Result<Router, HealthRegistryError> {
    config.validate()?;
    config.validate_names(&runtime.reports())?;
    let mut registry = HealthRegistry::from_legacy_registrations();
    for (name, check) in runtime.health_checks() {
        registry.register(name, move || check())?;
    }
    registry.validate(&config.health)?;
    Ok(build_router(
        config,
        registry,
        true,
        Some(runtime),
        Some(trust),
    ))
}

fn build_router(
    config: &ActuatorConfig,
    registry: HealthRegistry,
    valid: bool,
    runtime: Option<Arc<AppRuntime>>,
    trust: Option<Trust>,
) -> Router {
    let mut router = Router::new();
    if config.is_enabled("health") {
        router = router
            .route("/health", get(handlers::health))
            .route("/actuator/health", get(handlers::health));
    }
    if config.is_enabled("live") {
        router = router
            .route("/live", get(handlers::liveness))
            .route("/health/live", get(handlers::liveness))
            .route("/actuator/health/liveness", get(handlers::liveness))
            .route("/health/started", get(handlers::started))
            .route("/actuator/health/startup", get(handlers::started));
    }
    if config.is_enabled("ready") {
        router = router
            .route("/ready", get(handlers::readiness))
            .route("/health/ready", get(handlers::readiness))
            .route("/actuator/health/readiness", get(handlers::readiness));
    }
    if config.is_enabled("info") {
        router = router
            .route("/info", get(handlers::info))
            .route("/actuator/info", get(handlers::info));
    }
    if config.is_enabled("metrics") {
        router = router
            .route("/metrics", get(handlers::metrics))
            .route("/actuator/metrics", get(handlers::metrics));
    }
    let has_reports = runtime.as_ref().is_some_and(|runtime| {
        let reports = runtime.reports();
        reports
            .iter()
            .any(|report| config.is_enabled(report.name()))
    });
    if has_reports {
        router = router
            .route("/actuator", get(crate::reports::index))
            .route("/actuator/{report}", get(crate::reports::read))
            .route("/actuator/{report}/{action}", post(crate::reports::act));
    }
    router.layer(Extension(Arc::new(ActuatorState {
        config: config.clone(),
        health_registry: registry,
        health_selection_valid: valid,
        runtime,
        trust,
    })))
}

/// Returns the built-in paths that must not be shadowed by application routes.
pub fn reserved_routes(config: &ActuatorConfig) -> Vec<(&'static str, &'static str)> {
    if config.port.is_some() {
        return Vec::new();
    }
    ROUTES
        .iter()
        .copied()
        .filter(|(_, path)| match *path {
            "/health" | "/actuator/health" => config.is_enabled("health"),
            "/live"
            | "/health/live"
            | "/actuator/health/liveness"
            | "/health/started"
            | "/actuator/health/startup" => config.is_enabled("live"),
            "/ready" | "/health/ready" | "/actuator/health/readiness" => config.is_enabled("ready"),
            "/info" | "/actuator/info" => config.is_enabled("info"),
            "/metrics" | "/actuator/metrics" => config.is_enabled("metrics"),
            _ => false,
        })
        .collect()
}

const ROUTES: [(&str, &str); 14] = [
    ("GET", "/health"),
    ("GET", "/health/live"),
    ("GET", "/health/ready"),
    ("GET", "/health/started"),
    ("GET", "/live"),
    ("GET", "/ready"),
    ("GET", "/info"),
    ("GET", "/actuator/health"),
    ("GET", "/actuator/health/liveness"),
    ("GET", "/actuator/health/readiness"),
    ("GET", "/actuator/health/startup"),
    ("GET", "/actuator/info"),
    ("GET", "/metrics"),
    ("GET", "/actuator/metrics"),
];
