use std::collections::HashMap;
use std::time::Duration;

use axum::{extract::DefaultBodyLimit, Router};
use futures_util::FutureExt;
use tower_http::trace::TraceLayer;

use crate::{errors::WebError, registration::ControllerRegistration};
#[cfg(feature = "actuator")]
use scafra_actuator::{ActuatorConfig, HealthRegistry};

/// Joins a controller prefix and method path while preserving Axum route
/// syntax, including path parameters such as {id}.
pub fn join_paths(prefix: &str, path: &str) -> String {
    let prefix = prefix.trim_end_matches('/');
    let path = path.trim_start_matches('/');
    match (prefix.is_empty(), path.is_empty()) {
        (true, true) => "/".to_owned(),
        (true, false) => format!("/{path}"),
        (false, true) => prefix.to_owned(),
        (false, false) => format!("{prefix}/{path}"),
    }
}

/// Selected integrations and common HTTP middleware settings.
#[derive(Debug, Clone)]
pub struct RouterOptions {
    /// What is under `/actuator`.
    #[cfg(feature = "actuator")]
    pub actuator: ActuatorConfig,
    /// Who may use the routes.
    #[cfg(feature = "security")]
    pub security: scafra_security::SecurityConfig,
    /// How long a request may take.
    pub request_timeout: Option<Duration>,
    /// Global hard ceiling, also applied to raw/streamed bodies.
    pub max_request_body_bytes: usize,
    /// Settings consumed by Scafra's managed connection server.
    pub connection: crate::ConnectionOptions,
    /// Metrics, readiness and health checks of the application.
    pub runtime: std::sync::Arc<scafra_foundation::AppRuntime>,
    /// Writes errors as `application/problem+json`. Managed composition only.
    pub problem_details: bool,
    /// Adds browser protection headers. Managed composition only.
    pub security_headers: bool,
    /// Compresses responses when the client accepts it. Managed composition only.
    pub compression: bool,
    /// Lets other sites call the application. Managed composition only.
    pub cors: Option<tower_http::cors::CorsLayer>,
    /// Origins of pages that may open web sockets, besides the application's own.
    pub socket_origins: Vec<String>,
    /// Limits every address, before anything else looks at the request.
    /// Managed composition only.
    pub rate_limit: Option<crate::RateLimit>,
    /// Proxies that are believed when they name the client.
    pub trusted_proxies: Vec<crate::Network>,
    /// Middleware around all routes, inside Scafra's own layers.
    pub customize: Option<fn(Router) -> Router>,
    /// How versions of the API are chosen. Managed composition only.
    pub versioning: crate::Versioning,
    /// Where the OpenAPI document is, if anywhere.
    #[cfg(feature = "openapi")]
    pub documentation: Option<crate::Documentation>,
}
impl Default for RouterOptions {
    fn default() -> Self {
        Self {
            #[cfg(feature = "actuator")]
            actuator: Default::default(),
            #[cfg(feature = "security")]
            security: Default::default(),
            request_timeout: Some(Duration::from_secs(30)),
            max_request_body_bytes: 1_048_576,
            connection: Default::default(),
            runtime: Default::default(),
            problem_details: false,
            security_headers: false,
            compression: false,
            cors: None,
            socket_origins: Vec::new(),
            rate_limit: None,
            trusted_proxies: Vec::new(),
            customize: None,
            versioning: Default::default(),
            #[cfg(feature = "openapi")]
            documentation: None,
        }
    }
}
impl RouterOptions {
    /// Whether the options can be used together.
    pub fn validate(&self) -> Result<(), WebError> {
        crate::limits::validate_body_limit(self.max_request_body_bytes)?;
        if self
            .request_timeout
            .is_some_and(|timeout| timeout.is_zero() || timeout > Duration::from_secs(86_400))
        {
            return Err(WebError::Server(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "request_timeout must be greater than zero and at most one day",
            )));
        }
        self.connection.validate()
    }
}

/// What extensions put around the routes. The first one is the innermost.
#[derive(Clone, Default)]
pub struct OuterLayers(pub Vec<std::sync::Arc<dyn Fn(Router) -> Router + Send + Sync>>);

type Answer =
    std::pin::Pin<Box<dyn std::future::Future<Output = axum::response::Response> + Send + 'static>>;

/// Answers the requests that no route takes, in place of `404` and `405`. An
/// extension shares one. It knows who is calling, and refuses nobody.
#[derive(Clone)]
pub struct Fallback(std::sync::Arc<dyn Fn(axum::extract::Request) -> Answer + Send + Sync>);

impl std::fmt::Debug for Fallback {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Fallback").finish_non_exhaustive()
    }
}

impl Fallback {
    /// Answers what no route answers.
    pub fn new<F, Fut>(answer: F) -> Self
    where
        F: Fn(axum::extract::Request) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = axum::response::Response> + Send + 'static,
    {
        Self(std::sync::Arc::new(move |request| {
            Box::pin(answer(request))
        }))
    }

    fn install(self, router: Router) -> Router {
        let answer = axum::routing::any(move |request| (self.0)(request));
        #[cfg(feature = "security")]
        let answer = answer.layer(axum::middleware::from_fn(scafra_security::recognise_caller));
        let other_method = answer.clone();
        router
            .method_not_allowed_fallback(move |request: axum::extract::Request| {
                tower::ServiceExt::oneshot(other_method.clone(), request)
            })
            .fallback_service(answer)
    }
}

/// A validated router whose middleware has already been installed.
///
/// Use the finalized serving APIs to avoid reapplying global security. The
/// wrapper cannot be constructed from an unchecked Axum router.
#[derive(Debug, Clone)]
pub struct FinalizedRouter {
    pub(crate) router: Router,
    pub(crate) connection: crate::ConnectionOptions,
    pub(crate) overflow: crate::OverflowOptions,
}

impl FinalizedRouter {
    /// Exposes the guarded router for direct Axum/Tower interoperability.
    /// Passing it to a legacy Scafra serving API reapplies global middleware.
    pub fn into_router(self) -> Router {
        self.router
    }

    /// For the test support of the facade: the same connection settings around
    /// another router.
    #[doc(hidden)]
    pub fn map(self, change: impl FnOnce(Router) -> Router) -> Self {
        Self {
            router: change(self.router),
            connection: self.connection,
            overflow: self.overflow,
        }
    }

    /// Answers with HTTPS only.
    #[cfg(feature = "tls")]
    pub fn with_tls(mut self, tls: crate::tls::Tls) -> Self {
        self.connection.tls = Some(tls);
        self
    }

    /// What the server does with connections over `max_connections`.
    pub fn with_overflow(mut self, overflow: crate::OverflowOptions) -> Self {
        self.overflow = overflow;
        self
    }

    /// Nests the finalized router without reinstalling middleware or policy lookup.
    pub fn nest(self, prefix: &str) -> Self {
        Self {
            router: Router::new().nest(prefix, self.router),
            connection: self.connection,
            overflow: self.overflow,
        }
    }
}

/// Finalizes explicitly managed controller composition using route-local policies.
///
/// Generated handlers carry their own authorization guard, even through nesting.
/// Handwritten Axum routes must be explicitly wrapped with [`guard_axum_router`]
/// before merging. This API deliberately does not infer their security policy.
/// The legacy [`finish_router_with_options`] retains global raw-router security.
pub fn finish_managed_router(
    router: Router,
    routes: &[crate::registration::RouteMetadata],
    options: &RouterOptions,
) -> Result<FinalizedRouter, WebError> {
    options.validate()?;
    validate_routes_with_options(routes, options)?;
    let policies = authorization_metadata_for(routes);
    validate_authorization_metadata(&policies)?;
    #[cfg(feature = "security")]
    validate_security_config(&options.security, &policies)?;
    #[cfg(feature = "security")]
    if options.security.enabled
        && options.security.session.enabled
        && options
            .runtime
            .get::<scafra_security::Authenticators>()
            .is_none()
    {
        return Err(security_configuration_error(
            "`security.session.enabled` needs the crate `scafra-session`; add it with `scafra add sessions`",
        ));
    }
    #[cfg(not(feature = "security"))]
    if policies.iter().any(policy_requires_security) {
        return Err(security_configuration_error(
            "protected routes require the security Cargo feature",
        ));
    }
    #[cfg(feature = "openapi")]
    let router = match &options.documentation {
        Some(documentation) => router.merge(guard_axum_router(crate::docs::router(
            documentation,
            routes,
            &options.versioning,
        )?)),
        None => router,
    };
    let router = match crate::assets::router(routes) {
        // A route of the application under `/static` wins over all files.
        Some(assets)
            if !routes
                .iter()
                .any(|route| join_paths(route.prefix, route.path).starts_with("/static/")) =>
        {
            router.merge(assets)
        }
        _ => router,
    };
    let router = match options.runtime.get::<Fallback>() {
        Some(fallback) => fallback.install(router),
        None => router,
    };
    let layers = options.runtime.get::<OuterLayers>().unwrap_or_default();
    let router = layers.0.iter().fold(router, |router, layer| layer(router));
    let router = match options.customize {
        Some(customize) => customize(router),
        None => router,
    };
    let exceptions = crate::limits::Exceptions::of(routes);
    Ok(FinalizedRouter {
        router: crate::versioning::install(
            crate::stack::install(router, options, exceptions),
            routes,
            &options.versioning,
        ),
        connection: options.connection.clone(),
        overflow: crate::OverflowOptions::default(),
    })
}

/// Applies inherited application security to handwritten routes, before merging
/// them into a managed composition. Generated controllers already have guards.
pub fn guard_axum_router(router: Router) -> Router {
    #[cfg(feature = "security")]
    {
        scafra_security::guard_axum_router(router)
    }
    #[cfg(not(feature = "security"))]
    {
        router
    }
}

/// Generated route guard; policy identity is attached to the selected handler.
#[doc(hidden)]
pub fn route_guard(
    policy: scafra_foundation::RouteAuthorizationMetadata,
) -> impl tower::Layer<
    axum::routing::Route,
    Service = impl tower::Service<
        axum::extract::Request,
        Response = axum::response::Response,
        Error = std::convert::Infallible,
        Future = impl Send,
    > + Clone
                  + Send
                  + Sync
                  + 'static,
> + Clone
       + Send
       + Sync
       + 'static {
    tower::layer::layer_fn(move |route: axum::routing::Route| {
        tower::service_fn(move |request: axum::extract::Request| {
            let route = route.clone();
            let next = |request| crate::stack::run(route, request);
            authorize_route(request, next, policy).map(Ok)
        })
    })
}

/// What [`route_guard`] does with one request.
#[doc(hidden)]
pub fn authorize_route<F: std::future::Future<Output = axum::response::Response>>(
    request: axum::extract::Request,
    next: impl FnOnce(axum::extract::Request) -> F,
    policy: scafra_foundation::RouteAuthorizationMetadata,
) -> impl std::future::Future<Output = axum::response::Response> {
    #[cfg(feature = "security")]
    {
        scafra_security::authorize_route(request, next, policy)
    }
    #[cfg(not(feature = "security"))]
    {
        if validate_authorization_metadata(&[policy]).is_err() || policy_requires_security(&policy)
        {
            return std::future::ready(crate::errors::error_response(
                scafra_foundation::http_error::HttpError::Internal,
            ))
            .left_future();
        }
        next(request).right_future()
    }
}

/// Builds statically registered controllers using default integration options.
pub fn build_router() -> Result<Router, WebError> {
    build_router_with_options(&RouterOptions::default())
}

/// Creates only the selected operational endpoints.
pub fn operational_router(options: &RouterOptions) -> Result<Router, WebError> {
    #[cfg(feature = "actuator")]
    {
        Ok(scafra_actuator::try_router(&options.actuator)?)
    }
    #[cfg(not(feature = "actuator"))]
    {
        let _ = options;
        Ok(Router::new())
    }
}

/// Builds registered controllers, validates declarations, then applies middleware.
pub fn build_router_with_options(options: &RouterOptions) -> Result<Router, WebError> {
    let routes = default_controller_metadata(&[]);
    validate_routes_with_options(&routes, options)?;
    let router = register_default_controllers(operational_router(options)?, &[]);
    finish_router_with_options(router, &routes, options)
}

/// Validates route protection even when the security implementation is absent.
///
/// `routes` must describe every framework controller installed in `router`,
/// using unchanged declared prefixes/paths. This API cannot infer metadata for
/// arbitrary Axum routes or transform it after nesting/path rewrites.
pub fn finish_router_with_options(
    router: Router,
    routes: &[crate::registration::RouteMetadata],
    options: &RouterOptions,
) -> Result<Router, WebError> {
    validate_routes_with_options(routes, options)?;
    apply_middleware(router, routes, options)
}

// An opaque supplied Axum router already resolves installed route collisions.
// Linked registrations can include unused adapters, so only validate/enforce
// their authorization here rather than treating them as installed route pairs.
pub(crate) fn finish_supplied_router(
    router: Router,
    options: &RouterOptions,
) -> Result<Router, WebError> {
    apply_middleware(router, &default_controller_metadata(&[]), options)
}

fn apply_middleware(
    router: Router,
    routes: &[crate::registration::RouteMetadata],
    options: &RouterOptions,
) -> Result<Router, WebError> {
    options.validate()?;
    let router = security_middleware(router, routes, options)?;
    Ok(http_middleware(router, options))
}

fn security_middleware(
    router: Router,
    routes: &[crate::registration::RouteMetadata],
    options: &RouterOptions,
) -> Result<Router, WebError> {
    #[cfg(not(feature = "security"))]
    let _ = options;
    let policies = authorization_metadata_for(routes);
    validate_authorization_metadata(&policies)?;
    #[cfg(feature = "security")]
    validate_security_config(&options.security, &policies)?;
    #[cfg(not(feature = "security"))]
    if policies.iter().any(policy_requires_security) {
        return Err(security_configuration_error(
            "protected routes require the security Cargo feature",
        ));
    }
    #[cfg(feature = "security")]
    let router =
        scafra_security::layer_with_route_policies(router, options.security.clone(), policies);
    Ok(router)
}

/// The CORS layer answers every `OPTIONS` request, but only a preflight is for
/// the browser. Other `OPTIONS` requests pass it under another method name.
pub(crate) fn with_cors(router: Router, cors: tower_http::cors::CorsLayer) -> Router {
    use axum::{extract::Request, http::Method, middleware::Next, response::Response};

    #[derive(Clone)]
    struct Renamed;

    async fn rename(mut request: Request, next: Next) -> Response {
        let is_plain = request.method() == Method::OPTIONS
            && !request
                .headers()
                .contains_key(axum::http::header::ACCESS_CONTROL_REQUEST_METHOD);
        if let (true, Ok(name)) = (is_plain, Method::from_bytes(b"SCAFRA-OPTIONS")) {
            *request.method_mut() = name;
            request.extensions_mut().insert(Renamed);
        }
        next.run(request).await
    }

    async fn restore(mut request: Request, next: Next) -> Response {
        if request.extensions_mut().remove::<Renamed>().is_some() {
            *request.method_mut() = Method::OPTIONS;
        }
        next.run(request).await
    }

    router
        .layer(axum::middleware::from_fn(restore))
        .layer(cors)
        .layer(axum::middleware::from_fn(rename))
}

/// The panic hook has already reported the cause.
pub(crate) fn panicked(_: Box<dyn std::any::Any + Send>) -> axum::response::Response {
    scafra_foundation::error!(error_kind = "handler_panic", "a request handler panicked");
    crate::errors::error_response(scafra_foundation::http_error::HttpError::Internal)
}

/// Adds handwritten Axum routes to a managed composition. They follow the
/// security that is configured for the application.
#[doc(hidden)]
pub fn merge_axum_router(
    router: Router,
    added: Router,
    source: &'static str,
) -> Result<Router, WebError> {
    // Axum panics when two routers have the same route.
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        router.merge(guard_axum_router(added))
    }))
    .map_err(|_| {
        WebError::Server(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("the router from `{source}` has a route that already exists"),
        ))
    })
}

/// Creates operational endpoints that report on the running application.
#[doc(hidden)]
pub fn managed_operational_router(options: &RouterOptions) -> Result<Router, WebError> {
    #[cfg(feature = "actuator")]
    {
        if options.actuator.port.is_some() {
            return Ok(Router::new());
        }
        let router = scafra_actuator::router_with_runtime(
            &options.actuator,
            options.runtime.clone(),
            scafra_actuator::Trust::Role(has_role),
        )?;
        #[cfg(feature = "security")]
        let router = router.layer(axum::middleware::from_fn(scafra_security::recognise_caller));
        Ok(router)
    }
    #[cfg(not(feature = "actuator"))]
    {
        operational_router(options)
    }
}

#[cfg(feature = "actuator")]
#[allow(unused_variables)]
fn has_role(extensions: &axum::http::Extensions, role: &str) -> bool {
    #[cfg(feature = "security")]
    {
        extensions
            .get::<scafra_security::CurrentUser>()
            .is_some_and(|user| user.has_role(role))
    }
    #[cfg(not(feature = "security"))]
    false
}

/// The operational endpoints for a port of their own. `None` when they are on
/// the port of the application.
#[cfg(feature = "actuator")]
#[doc(hidden)]
pub fn separate_operational_router(
    options: &RouterOptions,
) -> Result<Option<FinalizedRouter>, WebError> {
    if options.actuator.port.is_none() {
        return Ok(None);
    }
    let router = scafra_actuator::router_with_runtime(
        &options.actuator,
        options.runtime.clone(),
        scafra_actuator::Trust::Network,
    )?;
    Ok(Some(FinalizedRouter {
        router: router.layer(tower_http::catch_panic::CatchPanicLayer::custom(panicked)),
        connection: options.connection.clone(),
        overflow: crate::OverflowOptions::default(),
    }))
}

/// Whether each route asks for authentication by itself.
#[cfg(feature = "openapi")]
pub(crate) fn protected_routes(routes: &[crate::registration::RouteMetadata]) -> Vec<bool> {
    let policies = authorization_metadata_for(routes);
    routes
        .iter()
        .map(|route| {
            policies.iter().any(|policy| {
                policy.controller == route.controller
                    && policy.method == route.method
                    && policy.prefix == route.prefix
                    && policy.path == route.path
                    && policy_requires_security(policy)
            })
        })
        .collect()
}

/// The roles and scopes of a route and its controller, in words.
fn requirements(policy: &scafra_foundation::RouteAuthorizationMetadata) -> Vec<String> {
    let mut parts = Vec::new();
    if policy.route_policy.mode == scafra_foundation::AuthorizationMode::Public {
        return parts;
    }
    for (place, policy) in [
        ("the controller", policy.controller_policy),
        ("the route", policy.route_policy),
    ] {
        for roles in policy.role_groups {
            parts.push(format!("role {} ({place})", roles.join(" or ")));
        }
        for scope in policy.required_scopes {
            parts.push(format!("scope {scope} ({place})"));
        }
    }
    parts
}

/// What a caller needs besides being signed in, for the API description.
#[cfg(feature = "openapi")]
pub(crate) fn access_of(route: &crate::registration::RouteMetadata) -> Option<String> {
    let policies = authorization_metadata_for(&[*route]);
    let parts = requirements(policies.first()?)
        .into_iter()
        .map(|part| match part.rsplit_once(" (") {
            Some((need, _)) => need.to_owned(),
            None => part,
        })
        .collect::<Vec<_>>();
    (!parts.is_empty()).then(|| parts.join(" and "))
}

/// Who may call each route, in words. `everywhere` is the setting that every
/// route needs a user unless it says otherwise.
#[doc(hidden)]
pub fn describe_access(
    routes: &[crate::registration::RouteMetadata],
    everywhere: bool,
) -> Vec<(crate::registration::RouteMetadata, String)> {
    use scafra_foundation::AuthorizationMode;
    let policies = authorization_metadata_for(routes);
    routes
        .iter()
        .map(|route| {
            let policy = policies.iter().find(|policy| {
                policy.controller == route.controller
                    && policy.method == route.method
                    && policy.prefix == route.prefix
                    && policy.path == route.path
            });
            let access = match policy {
                Some(policy) if policy.route_policy.mode == AuthorizationMode::Public => {
                    "public, because the route says so".to_owned()
                }
                Some(policy) => {
                    let parts = requirements(policy);
                    if !parts.is_empty() {
                        parts.join(" and ")
                    } else if policy_requires_security(policy) {
                        "a signed-in user, because the route or controller says so".to_owned()
                    } else if policy.controller_policy.mode == AuthorizationMode::Public {
                        "public, because the controller says so".to_owned()
                    } else if everywhere {
                        "a signed-in user, because `security.enabled` is true".to_owned()
                    } else {
                        "public, because nothing requires a user".to_owned()
                    }
                }
                None if everywhere => {
                    "a signed-in user, because `security.enabled` is true".to_owned()
                }
                None => "public, because nothing requires a user".to_owned(),
            };
            (*route, access)
        })
        .collect()
}

fn http_middleware(router: Router, options: &RouterOptions) -> Router {
    limits_middleware(router, options).layer(TraceLayer::new_for_http().make_span_with(
        |request: &axum::http::Request<_>| {
            tracing::debug_span!("request", method = %request.method(), version = ?request.version())
        },
    ))
}

fn limits_middleware(router: Router, options: &RouterOptions) -> Router {
    let router = router.layer(DefaultBodyLimit::max(options.max_request_body_bytes));
    let router = crate::limits::body_limit(router, options.max_request_body_bytes);
    request_timeout_layer(router, options.request_timeout)
}

fn policy_requires_security(policy: &scafra_foundation::RouteAuthorizationMetadata) -> bool {
    use scafra_foundation::AuthorizationMode;
    if policy.route_policy.mode == AuthorizationMode::Public {
        return false;
    }
    if policy.route_policy.mode == AuthorizationMode::Protected {
        return true;
    }
    policy.controller_policy.mode == AuthorizationMode::Protected
        || !policy.controller_policy.role_groups.is_empty()
        || !policy.controller_policy.required_scopes.is_empty()
        || !policy.route_policy.role_groups.is_empty()
        || !policy.route_policy.required_scopes.is_empty()
}

fn validate_authorization_metadata(
    policies: &[scafra_foundation::RouteAuthorizationMetadata],
) -> Result<(), WebError> {
    use scafra_foundation::AuthorizationMode;
    let mut seen = std::collections::HashSet::new();
    for metadata in policies {
        if !seen.insert((
            metadata.method.to_ascii_uppercase(),
            join_paths(metadata.prefix, metadata.path),
        )) {
            return Err(security_configuration_error(
                "duplicate authorization metadata for one method and path",
            ));
        }
        for policy in [metadata.controller_policy, metadata.route_policy] {
            if policy.mode == AuthorizationMode::Public
                && (!policy.role_groups.is_empty() || !policy.required_scopes.is_empty())
            {
                return Err(security_configuration_error(
                    "public policy cannot require roles or scopes",
                ));
            }
            if policy
                .role_groups
                .iter()
                .any(|group| group.is_empty() || group.iter().any(|role| role.trim().is_empty()))
                || policy
                    .required_scopes
                    .iter()
                    .any(|scope| scope.trim().is_empty())
            {
                return Err(security_configuration_error(
                    "authorization roles and scopes must be nonempty",
                ));
            }
        }
    }
    Ok(())
}

/// Builds the application router with configurable operational endpoints and
/// legacy process-wide health registrations.
///
/// Use [`build_router_with_actuator_and_health_registry`] to pass checks owned
/// by one application graph.
#[cfg(feature = "actuator")]
pub fn build_router_with_actuator(actuator: &ActuatorConfig) -> Result<Router, WebError> {
    build_router_with_options(&RouterOptions {
        actuator: actuator.clone(),
        ..Default::default()
    })
}

/// Builds the application router with legacy process-wide health registrations
/// and the supplied application security configuration.
///
/// Use [`build_router_with_actuator_and_health_registry_and_security`] to pass
/// checks owned by one application graph.
#[cfg(all(feature = "actuator", feature = "security"))]
pub fn build_router_with_actuator_and_security(
    actuator: &ActuatorConfig,
    security: &scafra_security::SecurityConfig,
) -> Result<Router, WebError> {
    build_router_with_timeout(actuator, security, RouterOptions::default().request_timeout)
}

/// Builds the default application router with checks owned by one graph.
#[cfg(feature = "actuator")]
pub fn build_router_with_actuator_and_health_registry(
    actuator: &ActuatorConfig,
    registry: HealthRegistry,
) -> Result<Router, WebError> {
    let options = RouterOptions {
        actuator: actuator.clone(),
        ..Default::default()
    };
    let routes = default_controller_metadata(&[]);
    validate_routes_with_options(&routes, &options)?;
    let router = scafra_actuator::router_with_health_registry(actuator, registry)?;
    finish_router_with_options(register_default_controllers(router, &[]), &routes, &options)
}

/// Builds the default application router with graph-scoped health checks and
/// the supplied application security configuration.
#[cfg(all(feature = "actuator", feature = "security"))]
pub fn build_router_with_actuator_and_health_registry_and_security(
    actuator: &ActuatorConfig,
    registry: HealthRegistry,
    security: &scafra_security::SecurityConfig,
) -> Result<Router, WebError> {
    let router = scafra_actuator::router_with_health_registry(actuator, registry)?;
    build_router_with_actuator_router(
        router,
        actuator,
        security,
        RouterOptions::default().request_timeout,
    )
}

#[cfg(all(feature = "actuator", feature = "security"))]
pub(crate) fn build_router_with_timeout(
    actuator: &ActuatorConfig,
    security: &scafra_security::SecurityConfig,
    request_timeout: Option<Duration>,
) -> Result<Router, WebError> {
    let router = scafra_actuator::try_router(actuator)?;
    build_router_with_actuator_router(router, actuator, security, request_timeout)
}

#[cfg(all(feature = "actuator", feature = "security"))]
fn build_router_with_actuator_router(
    router: Router,
    actuator: &ActuatorConfig,
    security: &scafra_security::SecurityConfig,
    request_timeout: Option<Duration>,
) -> Result<Router, WebError> {
    let routes = default_controller_metadata(&[]);
    validate_routes(&routes, actuator)?;
    let router = register_default_controllers(router, &[]);
    finish_router(router, &routes, actuator, security, request_timeout)
}

/// Compatibility wrapper for integrated applications.
#[cfg(all(feature = "actuator", feature = "security"))]
pub fn finish_router(
    router: Router,
    routes: &[crate::registration::RouteMetadata],
    actuator: &ActuatorConfig,
    security: &scafra_security::SecurityConfig,
    request_timeout: Option<Duration>,
) -> Result<Router, WebError> {
    finish_router_with_options(
        router,
        routes,
        &RouterOptions {
            actuator: actuator.clone(),
            security: security.clone(),
            request_timeout,
            ..Default::default()
        },
    )
}

fn authorization_metadata_for(
    routes: &[crate::registration::RouteMetadata],
) -> Vec<scafra_foundation::RouteAuthorizationMetadata> {
    inventory::iter::<scafra_foundation::ControllerAuthorizationRegistration>()
        .flat_map(|registration| registration.routes.iter().copied())
        .filter(|policy| {
            routes.iter().any(|route| {
                route.controller == policy.controller
                    && route.method == policy.method
                    && route.prefix == policy.prefix
                    && route.path == policy.path
            })
        })
        .collect()
}

#[cfg(feature = "security")]
fn validate_security_config(
    security: &scafra_security::SecurityConfig,
    policies: &[scafra_foundation::RouteAuthorizationMetadata],
) -> Result<(), WebError> {
    security.validate().map_err(security_configuration_error)?;
    let has_protected_route = policies.iter().any(policy_requires_security);
    if has_protected_route && !security.enabled {
        return Err(security_configuration_error(
            "security must be enabled when a controller or route requires authentication",
        ));
    }
    Ok(())
}

fn security_configuration_error(reason: &'static str) -> WebError {
    WebError::Server(std::io::Error::new(
        std::io::ErrorKind::InvalidInput,
        format!("invalid security configuration: {reason}"),
    ))
}

/// Compatibility validation with explicit actuator configuration.
#[cfg(feature = "actuator")]
pub fn validate_routes(
    routes: &[crate::registration::RouteMetadata],
    actuator: &ActuatorConfig,
) -> Result<(), WebError> {
    validate_routes_with_options(
        routes,
        &RouterOptions {
            actuator: actuator.clone(),
            ..Default::default()
        },
    )
}

/// Checks collisions against endpoints owned by the selected integrations.
pub fn validate_routes_with_options(
    routes: &[crate::registration::RouteMetadata],
    options: &RouterOptions,
) -> Result<(), WebError> {
    let mut seen = HashMap::<(String, String), &'static str>::new();
    #[cfg(feature = "actuator")]
    for (method, path) in scafra_actuator::reserved_routes(&options.actuator) {
        seen.insert(
            ((*method).to_owned(), (*path).to_owned()),
            "scafra-actuator",
        );
    }
    #[cfg(not(feature = "actuator"))]
    let _ = options;
    for route in routes {
        let key = (
            route.method.to_owned(),
            join_paths(route.prefix, route.path),
        );
        if let Some(first) = seen.insert(key.clone(), route.controller) {
            return Err(WebError::DuplicateRoute {
                method: key.0,
                path: key.1,
                first,
                second: route.controller,
            });
        }
    }
    Ok(())
}

/// Registers statically linked route adapters that were not included in typed
/// graph composition. Handwritten adapters can retain legacy behavior here;
/// generated controllers are registered from constructed graph instances.
pub fn register_default_controllers(mut router: Router, composed_controllers: &[&str]) -> Router {
    for registration in inventory::iter::<ControllerRegistration>() {
        if composed_controllers.contains(&registration.controller) {
            continue;
        }
        router = (registration.register)(router);
    }
    router
}

/// Compatibility bridge for inventory adapters in managed graph composition.
///
/// Handwritten adapters need their existing global/metadata enforcement even
/// though generated controllers carry local guards. Install each adapter's
/// security at its own routing boundary before merging, so Axum nesting strips
/// the mount prefix before any legacy metadata lookup. The outer application
/// context remains authoritative and supplies the shared verifier/cache.
#[doc(hidden)]
pub fn register_default_controllers_with_options(
    mut router: Router,
    composed_controllers: &[&str],
    options: &RouterOptions,
) -> Result<Router, WebError> {
    for registration in inventory::iter::<ControllerRegistration>() {
        if composed_controllers.contains(&registration.controller) {
            continue;
        }
        let registered = (registration.register)(Router::new());
        router = router.merge(security_middleware(
            registered,
            registration.routes,
            options,
        )?);
    }
    Ok(router)
}

/// Returns route metadata for linked controllers, excluding controllers that
/// typed composition will register itself.
pub fn default_controller_metadata(
    composed_controllers: &[&str],
) -> Vec<crate::registration::RouteMetadata> {
    inventory::iter::<ControllerRegistration>()
        .filter(|registration| !composed_controllers.contains(&registration.controller))
        .flat_map(|registration| registration.routes.iter().copied())
        .collect()
}

/// Adds a local deadline; an enclosing deadline remains a hard ceiling.
/// `None` adds no local timer and cannot disable an outer deadline.
pub fn with_request_timeout(
    router: Router,
    request_timeout: Option<Duration>,
) -> Result<Router, WebError> {
    if request_timeout
        .is_some_and(|timeout| timeout.is_zero() || timeout > Duration::from_secs(86_400))
    {
        return Err(WebError::Server(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "request_timeout must be greater than zero and at most one day",
        )));
    }
    Ok(request_timeout_layer(router, request_timeout))
}

fn request_timeout_layer(router: Router, request_timeout: Option<Duration>) -> Router {
    match request_timeout {
        Some(_) => router.layer(axum::middleware::from_fn(
            move |request: axum::extract::Request, next: axum::middleware::Next| {
                crate::limits::before(request_timeout, next.run(request))
            },
        )),
        None => router,
    }
}
