//! Axum router middleware and HTTP authentication/authorization responses.

use crate::{
    audit::Origin,
    authentication::{authenticate, Principal},
    config::SecurityConfig,
    identity::{AuthenticationError, Authenticators, CurrentUser},
    jwks::JwksCache,
    policy::{
        matching_policy, resolve_policy, ResolvedPolicy, RouteAuthorizationMetadata,
        RoutePolicyMatcher,
    },
    AuditEvent, AuthorizationMode, AuthorizationPolicy,
};
use axum::{
    http::{request::Parts, HeaderMap, HeaderValue, Method, Request, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    Router,
};
use futures_util::{future::BoxFuture, FutureExt};
use scafra_foundation::http_error::HttpError;
use std::{
    future::{ready, Future},
    sync::Arc,
};

/// Shared authentication configuration and verifier cache for one application.
///
/// The outermost context is authoritative when routers are composed. Contexts
/// never expose credentials or authenticated principals through the public API.
#[derive(Clone)]
pub struct SecurityContext(Arc<SecurityState>);

struct SecurityState {
    invalid_configuration: bool,
    config: SecurityConfig,
    jwks: JwksCache,
    #[cfg(feature = "jwt")]
    tokens: crate::jwt::Tokens,
    authenticators: Authenticators,
}

#[derive(Clone)]
struct Authenticated {
    context: SecurityContext,
    principal: Arc<Principal>,
}

impl SecurityContext {
    /// The context of an application, with the ways to sign in that libraries
    /// add.
    #[doc(hidden)]
    pub fn new(config: SecurityConfig, authenticators: Authenticators) -> Self {
        Self(Arc::new(SecurityState {
            invalid_configuration: config.validate().is_err(),
            jwks: JwksCache::new(&config.jwt),
            #[cfg(feature = "jwt")]
            tokens: crate::jwt::Tokens::new(&config.jwt),
            config,
            authenticators,
        }))
    }

    fn install(&self, request: &mut Request<axum::body::Body>) -> Self {
        if let Some(context) = request.extensions().get::<Self>() {
            return context.clone();
        }
        request.extensions_mut().insert(self.clone());
        self.clone()
    }

    /// Lets the routes know the context. The answer is for a configuration
    /// that nothing may run with.
    #[doc(hidden)]
    #[allow(clippy::result_large_err)]
    pub fn prepare(&self, request: &mut Request<axum::body::Body>) -> Result<(), Response> {
        let context = self.install(request);
        if context.0.invalid_configuration {
            return Err(misconfigured(Some(&context.0)));
        }
        Ok(())
    }
}

/// Installs a shared security context without guessing policies from URI paths.
///
/// Managed routes enforce their own declarations with [`authorize_route`].
/// Handwritten routes must be guarded explicitly with [`guard_axum_router`] or
/// use the legacy application-wide [`layer`] API.
pub fn context_layer(router: Router, config: SecurityConfig) -> Router {
    context_layer_with(router, config, Authenticators::default())
}

/// [`context_layer`] with the ways to sign in that libraries add.
pub fn context_layer_with(
    router: Router,
    config: SecurityConfig,
    authenticators: Authenticators,
) -> Router {
    let context = SecurityContext::new(config, authenticators);
    router.layer(axum::middleware::from_fn(
        move |mut request: Request<axum::body::Body>, next: Next| {
            let prepared = context.prepare(&mut request);
            async move {
                match prepared {
                    Ok(()) => next.run(request).await,
                    Err(response) => response,
                }
            }
        },
    ))
}

/// Applies inherited application security to handwritten Axum routes.
///
/// Call this before merging managed controllers, whose local guards implement
/// explicit public overrides. The application must install a security context.
pub fn guard_axum_router(router: Router) -> Router {
    const INHERITED: RouteAuthorizationMetadata = RouteAuthorizationMetadata {
        controller: "",
        method: "",
        prefix: "",
        path: "",
        controller_policy: AuthorizationPolicy::inherit(),
        route_policy: AuthorizationPolicy::inherit(),
    };
    router.layer(axum::middleware::from_fn(
        |request: Request<axum::body::Body>, next: Next| async move {
            if request.extensions().get::<SecurityContext>().is_none() {
                return misconfigured(None);
            }
            authorize_route(request, |request| next.run(request), INHERITED).await
        },
    ))
}

/// Enforces the declaration attached to the actual selected handler.
///
/// This guard is independent of URI matching and survives Axum nesting. A
/// protected declaration without an installed security context fails closed.
///
/// `next` answers the request when it is allowed.
pub fn authorize_route<F: Future<Output = Response>>(
    request: Request<axum::body::Body>,
    next: impl FnOnce(Request<axum::body::Body>) -> F,
    metadata: RouteAuthorizationMetadata,
) -> impl Future<Output = Response> {
    let context = request.extensions().get::<SecurityContext>().cloned();
    let policy = valid_metadata(&metadata).then(|| resolve_policy(&metadata));
    match (context, policy) {
        (Some(context), Some(policy)) => {
            enforce(context, Some(policy), request, next).left_future()
        }
        (None, Some(policy)) if !policy.is_protected() => {
            next(request).left_future().right_future()
        }
        (context, _) => {
            let state = context.as_ref().map(|context| &*context.0);
            ready(misconfigured(state)).right_future().right_future()
        }
    }
}

/// Applies application-wide security to an application router.
pub fn layer(router: Router, config: SecurityConfig) -> Router {
    layer_with_route_policies(router, config, Vec::new())
}

/// Applies application-wide and legacy URI-indexed authorization policies.
///
/// Generated route guards independently enforce their declarations. For
/// transformed managed routes use context-only finalization, avoiding an outer
/// URI policy preventing a route-local public override.
pub fn layer_with_route_policies(
    router: Router,
    config: SecurityConfig,
    policies: Vec<RouteAuthorizationMetadata>,
) -> Router {
    let context = SecurityContext::new(config, Authenticators::default());
    let mut seen = std::collections::HashSet::new();
    let invalid_policies = policies.iter().any(|policy| {
        !seen.insert((
            policy.method.to_ascii_uppercase(),
            crate::policy::join_paths(policy.prefix, policy.path),
        )) || !valid_metadata(policy)
    });
    let policies = Arc::new(RoutePolicyMatcher::new(policies));
    router.layer(axum::middleware::from_fn(
        move |mut request: Request<axum::body::Body>, next: Next| {
            let context = context.install(&mut request);
            let policies = Arc::clone(&policies);
            async move {
                if invalid_policies {
                    return misconfigured(Some(&context.0));
                }
                if !context.0.invalid_configuration
                    && !context.0.config.enabled
                    && !policies.has_protected_routes()
                {
                    return next.run(request).await;
                }
                let policy = if policies.is_empty() {
                    None
                } else {
                    matching_policy(&policies, request.method(), request.uri().path())
                };
                enforce(context, policy, request, |request| next.run(request)).await
            }
        },
    ))
}

fn valid_metadata(metadata: &RouteAuthorizationMetadata) -> bool {
    [metadata.controller_policy, metadata.route_policy]
        .iter()
        .all(|declaration| {
            !(declaration.mode == AuthorizationMode::Public
                && (!declaration.role_groups.is_empty() || !declaration.required_scopes.is_empty()))
                && declaration.role_groups.iter().all(|group| {
                    !group.is_empty() && group.iter().all(|role| !role.trim().is_empty())
                })
                && declaration
                    .required_scopes
                    .iter()
                    .all(|scope| !scope.trim().is_empty())
        })
}

/// Who may go on, and as whom.
struct Entry {
    user: Option<CurrentUser>,
    /// Kept for a guard inside this one.
    authenticated: Option<Authenticated>,
}

async fn enforce<F: Future<Output = Response>>(
    context: SecurityContext,
    policy: Option<ResolvedPolicy>,
    request: Request<axum::body::Body>,
    next: impl FnOnce(Request<axum::body::Body>) -> F,
) -> Response {
    let (parts, body) = request.into_parts();
    match decide(&context, policy, &parts).await {
        Ok(Some(entry)) => run_as(entry, Request::from_parts(parts, body), next).await,
        Ok(None) => next(Request::from_parts(parts, body)).await,
        Err(response) => response,
    }
}

/// `None` when security is not enabled and the route does not need it.
async fn decide(
    context: &SecurityContext,
    policy: Option<ResolvedPolicy>,
    parts: &Parts,
) -> Result<Option<Entry>, Response> {
    let state = &context.0;
    if state.invalid_configuration {
        return Err(misconfigured(Some(state)));
    }
    if policy.is_some_and(ResolvedPolicy::is_public) {
        return open(context, parts).await;
    }
    let route_protected = policy.is_some_and(ResolvedPolicy::is_protected);
    // Axum rewrites the URI while descending through nested routers. Global
    // permit paths describe the externally requested path, not the local mount.
    let original_uri = parts.extensions.get::<axum::extract::OriginalUri>();
    let path = original_uri.map_or_else(|| parts.uri.path(), |uri| uri.0.path());
    let globally_protected = state.config.enabled && !state.config.is_permitted(path);
    if !route_protected && !globally_protected {
        return open(context, parts).await;
    }
    // Disabled security cannot authenticate explicitly protected routes.
    if !state.config.enabled {
        return Err(misconfigured(Some(state)));
    }
    let principal = match identify(context, parts, true).await {
        Ok(Caller::Known(principal)) => principal,
        Ok(caller) => {
            if caller == Caller::Wrong {
                note(parts, AuditEvent::new("login_failed")).await;
            }
            return Err(denied(state, StatusCode::UNAUTHORIZED, Some(parts)));
        }
        Err(error) => return Err(unavailable(state, &error)),
    };
    let user = CurrentUser(Arc::clone(&principal));
    if !is_authorized(state, &policy.unwrap_or_default(), &principal) {
        note(parts, AuditEvent::new("access_denied").user(&user)).await;
        return Err(denied(state, StatusCode::FORBIDDEN, Some(parts)));
    }
    Ok(Some(Entry {
        user: Some(user),
        authenticated: Some(Authenticated {
            context: context.clone(),
            principal,
        }),
    }))
}

/// In a box of its own, because few requests need the space.
fn note(parts: &Parts, event: AuditEvent) -> BoxFuture<'_, ()> {
    crate::audit::record(&parts.extensions, event.request(parts)).boxed()
}

fn is_authorized(state: &SecurityState, policy: &ResolvedPolicy, principal: &Principal) -> bool {
    let of_tokens = principal
        .is_jwt
        .then_some(&state.config.jwt.required_scopes);
    let mut scopes = policy
        .controller_scopes
        .iter()
        .chain(policy.route_scopes)
        .copied()
        .chain(of_tokens.into_iter().flatten().map(String::as_str));
    policy
        .controller_role_groups
        .iter()
        .chain(policy.route_role_groups)
        .all(|group| group.iter().any(|role| principal.roles.contains(*role)))
        && scopes.all(|scope| principal.scopes.contains(scope))
}

/// A route that anyone can reach. The caller is known when there is a session.
async fn open(context: &SecurityContext, parts: &Parts) -> Result<Option<Entry>, Response> {
    if !context.0.config.enabled {
        return Ok(None);
    }
    let user = match identify(context, parts, false).await {
        Ok(Caller::Known(principal)) => Some(CurrentUser(principal)),
        Ok(Caller::Nobody | Caller::Wrong) => None,
        Err(error) => return Err(unavailable(&context.0, &error)),
    };
    Ok(Some(Entry {
        user,
        authenticated: None,
    }))
}

/// Lets routes with a check of their own know who is calling. Nobody is turned
/// away here, so a health check works whatever the request has in it.
pub async fn recognise_caller(request: Request<axum::body::Body>, next: Next) -> Response {
    let context = request.extensions().get::<SecurityContext>().cloned();
    let Some(context) = context.filter(|context| context.0.config.enabled) else {
        return next.run(request).await;
    };
    let (parts, body) = request.into_parts();
    let user = match identify(&context, &parts, true).await {
        Ok(Caller::Known(principal)) => Some(CurrentUser(principal)),
        _ => None,
    };
    let entry = Entry {
        user,
        authenticated: None,
    };
    let request = Request::from_parts(parts, body);
    run_as(entry, request, |request| next.run(request)).await
}

fn run_as<F: Future<Output = Response>>(
    entry: Entry,
    mut request: Request<axum::body::Body>,
    next: impl FnOnce(Request<axum::body::Body>) -> F,
) -> impl Future<Output = Response> {
    let token = entry
        .user
        .as_ref()
        .filter(|user| user.0.is_jwt)
        .and_then(|_| token_of(request.headers()));
    if let Some(authenticated) = entry.authenticated {
        request.extensions_mut().insert(authenticated);
    }
    if let Some(user) = &entry.user {
        request.extensions_mut().insert(user.clone());
    }
    let origin = Origin::of(&request);
    let caller = crate::identity::Caller::new(entry.user);
    crate::identity::with_caller(
        &caller,
        scafra_foundation::caller::with_token(token, next(request)),
    )
    .then(move |response| {
        let refused = caller.take_refused();
        if refused.is_empty() {
            return ready(response).left_future();
        }
        let recorded = async move {
            origin.record(refused).await;
            response
        };
        recorded.boxed().right_future()
    })
}

/// The token that said who is calling, for clients that send it on.
fn token_of(headers: &HeaderMap) -> Option<scafra_foundation::Secret> {
    let value = headers.get(axum::http::header::AUTHORIZATION)?;
    let (_, token) = value.to_str().ok()?.split_once(' ')?;
    Some(scafra_foundation::Secret::new(token.to_owned()))
}

#[derive(PartialEq, Eq)]
enum Caller {
    Known(Arc<Principal>),
    /// The request has nothing that says who it is from.
    Nobody,
    /// It has, but it is not valid.
    Wrong,
}

/// Reads the `Authorization` header when `credentials` is `true`, and asks the
/// other ways to recognise a caller when there is none.
async fn identify(
    context: &SecurityContext,
    parts: &Parts,
    credentials: bool,
) -> Result<Caller, AuthenticationError> {
    let state = &context.0;
    if state.invalid_configuration {
        return Ok(Caller::Wrong);
    }
    if let Some(known) = parts
        .extensions
        .get::<Authenticated>()
        .filter(|authenticated| Arc::ptr_eq(&authenticated.context.0, &context.0))
    {
        return Ok(Caller::Known(Arc::clone(&known.principal)));
    }
    #[cfg(feature = "test")]
    if let Some(user) = parts.extensions.get::<TestUser>() {
        return Ok(Caller::Known(Arc::new(Principal {
            roles: user.roles.iter().cloned().collect(),
            scopes: user.scopes.iter().cloned().collect(),
            is_jwt: false,
            name: Some(user.name.clone()),
            tenant: user.tenant.clone(),
            ends: None,
        })));
    }
    let mut values = parts
        .headers
        .get_all(axum::http::header::AUTHORIZATION)
        .iter();
    match (values.next(), values.next()) {
        (Some(_), Some(_)) => return Ok(Caller::Wrong),
        (Some(value), None) => {
            if !credentials {
                return Ok(Caller::Nobody);
            }
            let known = authenticate(
                &state.config,
                &state.jwks,
                #[cfg(feature = "jwt")]
                &state.tokens,
                value.to_str().ok(),
            )
            .await;
            return Ok(known.map_or(Caller::Wrong, Caller::Known));
        }
        (None, _) => {}
    }
    for authenticator in &state.authenticators.0 {
        if let Some(user) = authenticator.authenticate(parts).await? {
            return Ok(Caller::Known(user.0));
        }
    }
    Ok(service(state, parts).map_or(Caller::Nobody, Caller::Known))
}

/// The service that a certificate belongs to. It is asked last: a service that
/// sends the token of a person on works for that person.
fn service(state: &SecurityState, parts: &Parts) -> Option<Arc<Principal>> {
    if state.config.certificates.is_empty() {
        return None;
    }
    let certificate = parts
        .extensions
        .get::<scafra_foundation::PeerCertificate>()?;
    // A browser shows a certificate to every page that sends a request, so a
    // request from another site must not count as one from its owner.
    let is_from_elsewhere = parts
        .headers
        .get("sec-fetch-site")
        .is_some_and(|site| site != "same-origin" && site != "none");
    if is_from_elsewhere {
        return None;
    }
    certificate.names().iter().find_map(|name| {
        let mut known = state.config.certificates.iter();
        let access = known.find(|known| known.name == *name)?;
        Some(Arc::new(Principal {
            name: Some(name.clone()),
            roles: access.roles.iter().cloned().collect(),
            scopes: access.scopes.iter().cloned().collect(),
            tenant: access.tenant.clone(),
            is_jwt: false,
            ends: None,
        }))
    })
}

impl<S: Send + Sync> axum::extract::FromRequestParts<S> for CurrentUser {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        if let Some(user) = parts.extensions.get::<Self>() {
            return Ok(user.clone());
        }
        Err(match parts.extensions.get::<SecurityContext>() {
            Some(context) if context.0.config.enabled => {
                denied(&context.0, StatusCode::UNAUTHORIZED, Some(parts))
            }
            _ => misconfigured(None),
        })
    }
}

impl<S: Send + Sync> axum::extract::OptionalFromRequestParts<S> for CurrentUser {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut Parts,
        _state: &S,
    ) -> Result<Option<Self>, Self::Rejection> {
        Ok(parts.extensions.get::<Self>().cloned())
    }
}

/// A caller for tests. It only works for requests created inside the process:
/// nothing in a network request can add it.
#[cfg(feature = "test")]
#[derive(Debug, Clone, Default)]
pub struct TestUser {
    /// The name.
    pub name: String,
    /// The roles.
    pub roles: Vec<String>,
    /// The scopes.
    pub scopes: Vec<String>,
    /// The tenant.
    pub tenant: Option<String>,
}

fn denied(state: &SecurityState, status: StatusCode, parts: Option<&Parts>) -> Response {
    if state.config.hide_unauthorized {
        return StatusCode::NOT_FOUND.into_response();
    }
    if status != StatusCode::UNAUTHORIZED {
        return error_response(HttpError::Forbidden);
    }
    if let Some(login) = parts.and_then(|parts| login_page(state, parts)) {
        return login;
    }
    let mut response = error_response(HttpError::Unauthorized);
    let headers = response.headers_mut();
    let mut offer = |scheme| {
        headers.append(axum::http::header::WWW_AUTHENTICATE, scheme);
    };
    // Advertise only configured schemes, including both when supported.
    if state.config.jwt.enabled || state.config.bearer_token.is_some() {
        offer(HeaderValue::from_static("Bearer"));
    }
    if state.config.basic.username.is_some() && state.config.basic.password.is_some() {
        offer(HeaderValue::from_static("Basic realm=\"Scafra\""));
    }
    if !state.config.certificates.is_empty() {
        offer(HeaderValue::from_static(
            "ClientCertificate realm=\"Scafra\"",
        ));
    }
    for authenticator in &state.authenticators.0 {
        offer(authenticator.challenge());
    }
    if !headers.contains_key(axum::http::header::WWW_AUTHENTICATE) {
        return misconfigured(Some(state));
    }
    response
}

/// A person who opens a page is sent to the login, and back afterwards.
fn login_page(state: &SecurityState, parts: &Parts) -> Option<Response> {
    let session = &state.config.session;
    let login = session.login_path.as_deref().filter(|_| session.enabled)?;
    if parts.headers.contains_key("hx-request") {
        return Some(login_for_htmx(login, parts));
    }
    let wants_html = parts
        .headers
        .get(axum::http::header::ACCEPT)
        .and_then(|accept| accept.to_str().ok())
        .is_some_and(|accept| accept.contains("text/html"));
    if !matches!(parts.method, Method::GET | Method::HEAD) || !wants_html {
        return None;
    }
    let original = parts.extensions.get::<axum::extract::OriginalUri>();
    let uri = original.map_or(&parts.uri, |uri| &uri.0);
    let path = uri.path_and_query()?.as_str();
    if uri.path() == login {
        return None;
    }
    let headers = [
        (axum::http::header::LOCATION, and_back(login, path)),
        (axum::http::header::CACHE_CONTROL, "no-store".to_owned()),
    ];
    Some((StatusCode::SEE_OTHER, headers).into_response())
}

/// HTMX asks for a part of a page. The whole browser goes to the login, and
/// comes back to the page that the person was looking at.
fn login_for_htmx(login: &str, parts: &Parts) -> Response {
    let page = parts
        .headers
        .get("hx-current-url")
        .and_then(|url| url.to_str().ok())
        .and_then(|url| url.parse::<axum::http::Uri>().ok())
        .and_then(|url| Some(url.path_and_query()?.as_str().to_owned()));
    let address = page.map_or_else(|| login.to_owned(), |page| and_back(login, &page));
    let mut response = error_response(HttpError::Unauthorized);
    if let Ok(address) = HeaderValue::from_str(&address) {
        response.headers_mut().insert("hx-redirect", address);
    }
    response
}

fn and_back(login: &str, path: &str) -> String {
    let mut address = format!("{login}?next=");
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"/-_.~".contains(&byte) {
            address.push(char::from(byte));
        } else {
            address.push_str(&format!("%{byte:02X}"));
        }
    }
    address
}

/// Nobody can say who the caller is, for example because a database is down.
fn unavailable(state: &SecurityState, error: &AuthenticationError) -> Response {
    scafra_foundation::error!(%error, "the caller could not be recognised");
    misconfigured(Some(state))
}

// Server-side security setup failures cannot be corrected by client credentials.
// Preserve concealment when its configuration is available, otherwise fail closed
// without issuing a 401 or advertising an authenticator that does not exist.
fn misconfigured(state: Option<&SecurityState>) -> Response {
    if state.is_some_and(|state| state.config.hide_unauthorized) {
        StatusCode::NOT_FOUND.into_response()
    } else {
        error_response(HttpError::Internal)
    }
}

fn error_response(error: HttpError) -> Response {
    let status = StatusCode::from_u16(error.status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    (status, axum::Extension(error.problem()), axum::Json(error)).into_response()
}
