use axum::Router;
use scafra_foundation::AuthorizationPolicy;

/// One route as declared by a controller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RouteMetadata {
    /// The controller, or the module of a function.
    pub controller: &'static str,
    /// Such as `GET`.
    pub method: &'static str,
    /// The beginning of the path, from the controller.
    pub prefix: &'static str,
    /// The rest of the path.
    pub path: &'static str,
}

/// Link-time registration record emitted by the routes attribute.
pub struct ControllerRegistration {
    /// The controller.
    pub controller: &'static str,
    /// Adds its routes to a router.
    pub register: fn(Router) -> Router,
    /// Its routes.
    pub routes: &'static [RouteMetadata],
}

inventory::collect!(ControllerRegistration);

/// Limits of one route that replace those of the application, emitted by
/// `#[limits]`.
#[doc(hidden)]
pub struct RouteLimits {
    pub controller: &'static str,
    pub method: &'static str,
    pub prefix: &'static str,
    pub path: &'static str,
    pub body: Option<usize>,
    pub timeout: Option<std::time::Duration>,
}

inventory::collect!(RouteLimits);

/// A route that belongs to one version of the API, emitted by the route macros.
#[doc(hidden)]
pub struct VersionedRoute {
    pub controller: &'static str,
    pub method: &'static str,
    /// Prefix and path with the version in them, as in [`RouteMetadata`].
    pub prefix: &'static str,
    pub path: &'static str,
    /// Prefix and path as written, where `{version}` may stand.
    pub written_prefix: &'static str,
    pub written_path: &'static str,
    /// Zero for a route without a version.
    pub version: u32,
}

inventory::collect!(VersionedRoute);

/// Implemented by generated controller route adapters.
///
/// Generated adapters install route-local authorization guards with their
/// handlers. Roles/scopes remain attached through Axum nesting and merging.
/// Protected handlers deny requests if no enabled security context is installed.
/// Use `finish_managed_router` for explicit managed composition, and its typed
/// finalized serving boundary to preserve nested public overrides. Handwritten
/// implementations must provide their own guard or use legacy global security.
pub trait ControllerRoutes: Send + Sync + 'static {
    /// Adds the routes to a router.
    fn register_routes(router: Router) -> Router
    where
        Self: Default,
    {
        Self::register_routes_with(router, Self::default())
    }

    /// Registers this already constructed controller instance. Generated
    /// adapters override this method. Handwritten adapters retain the older
    /// default-constructed fallback when their type implements `Default`.
    fn register_routes_with(router: Router, _controller: Self) -> Router
    where
        Self: Default,
    {
        Self::register_routes(router)
    }

    /// Static routes used by graph-composed startup validation.
    fn route_metadata() -> &'static [RouteMetadata] {
        &[]
    }
}

/// Implemented by the controller attribute to make its URL prefix available
/// to the generated route table without runtime reflection.
pub trait ControllerPrefix {
    /// The beginning of every path.
    const PREFIX: &'static str;

    /// The version of the API that the routes belong to. Zero is no version.
    const VERSION: u32 = 0;

    /// Controller-wide policy inherited by routes unless explicitly
    /// overridden. The default keeps handwritten implementations compatible.
    const AUTHORIZATION_POLICY: AuthorizationPolicy = AuthorizationPolicy::inherit();
}
