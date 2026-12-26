#![forbid(unsafe_code)]
#![warn(missing_docs)]
//! Moves an old system to Scafra, one route at a time.
//!
//! ```yaml
//! proxy:
//!   url: http://old-shop.internal:8080
//! ```
//!
//! Each request that no route of the application takes goes to the old system.
//! Write `#[get("/orders/{id}")]`, and only that method and address is taken
//! over. Bodies are passed on as they arrive, in both directions.
//!
//! ## What the old system sees
//!
//! - The request, with its `Authorization` and its cookies. The cookie of the
//!   sessions of Scafra stays here.
//! - `X-Forwarded-For`, `X-Forwarded-Proto` and `X-Forwarded-Host`.
//! - `traceparent`, so both systems are in the same trace.
//! - Who is signed in here, as a token in `X-Forwarded-User-Token`, when
//!   `proxy.user_secret` is set. It is a JWT for one minute, signed with HS256:
//!   `sub`, `tenant`, `roles`, and `iss` with the name of the application. Each
//!   framework has a library that reads it.
//!
//! What a client writes in these headers itself never arrives.
//!
//! The old system still decides who may do what on its routes: Scafra lets
//! everybody through, unless `proxy.only_users` is `true`.
//!
//! Web sockets are not passed on.

use std::{net::SocketAddr, sync::Arc, time::Duration};

use futures_util::TryStreamExt;
use jsonwebtoken::{EncodingKey, Header};
use reqwest::redirect::Policy;
use scafra::{
    extension::Extension,
    foundation::{tracecontext, ClientAddress},
    prelude::*,
    web::{
        axum::{
            body::Body,
            extract::{ConnectInfo, Request},
            http::{header, uri::Scheme, HeaderMap, HeaderName, HeaderValue},
            response::IntoResponse,
        },
        Fallback, Problem,
    },
};
use serde::{Deserialize, Serialize};
use url::Url;

const USER_TOKEN: HeaderName = HeaderName::from_static("x-forwarded-user-token");
const PROTO: HeaderName = HeaderName::from_static("x-forwarded-proto");
const TOKEN_SECONDS: i64 = 60;
const SHORTEST_SECRET: usize = 32;

/// They belong to one connection, as RFC 9110 says.
const OF_THE_CONNECTION: [HeaderName; 8] = [
    header::CONNECTION,
    header::PROXY_AUTHENTICATE,
    header::PROXY_AUTHORIZATION,
    header::TE,
    header::TRAILER,
    header::TRANSFER_ENCODING,
    header::UPGRADE,
    HeaderName::from_static("keep-alive"),
];

/// What old systems believe about a request when it comes from a proxy. Those
/// that are true are written again.
const ABOUT_THE_CLIENT: [&str; 11] = [
    "forwarded",
    "x-forwarded-by",
    "x-forwarded-port",
    "x-forwarded-prefix",
    "x-forwarded-server",
    "x-forwarded-ssl",
    "x-real-ip",
    "x-client-ip",
    "true-client-ip",
    // Some find the page with these instead of the address.
    "x-original-url",
    "x-rewrite-url",
];

/// The section `proxy` of the configuration.
#[derive(Debug, Clone, Serialize, Deserialize, Config)]
#[config(prefix = "proxy")]
#[serde(default)]
pub struct ProxySettings {
    /// Where the old system is. Nothing is passed on without it.
    pub url: Option<String>,
    /// At least 32 bytes, which the old system also knows.
    pub user_secret: Option<Secret>,
    /// Refuses everybody who is not signed in here.
    pub only_users: bool,
    /// Until the old system begins to answer.
    pub timeout_ms: u64,
    /// The old system sees the address that the client used, instead of its
    /// own. Some systems write links with it.
    pub keep_host: bool,
}

impl Default for ProxySettings {
    fn default() -> Self {
        Self {
            url: None,
            user_secret: None,
            only_users: false,
            timeout_ms: 30_000,
            keep_host: false,
        }
    }
}

/// Why the application cannot stand in front of the old one.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ProxyError {
    /// `proxy.url` is not an address.
    #[error("`proxy.url` must look like `http://old-system:8080`, without a login")]
    Url,
    /// The secret for the old application is missing or too short.
    #[error("`proxy.user_secret` needs at least 32 bytes")]
    Secret,
    /// The connection to the old application cannot be made.
    #[error("the client could not be made: {0}")]
    Client(#[from] reqwest::Error),
    /// The configuration is not valid.
    #[error(transparent)]
    Settings(#[from] scafra::ConfigError),
}

/// Passes requests on.
#[derive(Clone)]
pub struct Proxy(Arc<State>);

struct State {
    base: Option<Url>,
    http: reqwest::Client,
    settings: ProxySettings,
    session_cookie: String,
    application: &'static str,
    clock: Clock,
}

impl std::fmt::Debug for Proxy {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Proxy").finish_non_exhaustive()
    }
}

#[derive(Serialize)]
struct Claims<'a> {
    iss: &'a str,
    sub: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    tenant: Option<&'a str>,
    roles: Vec<&'a str>,
    iat: i64,
    exp: i64,
}

/// Makes the [`Proxy`] of the configuration.
#[provides(keep)]
pub fn proxy(
    settings: Settings<ProxySettings>,
    clock: Clock,
    extension: Extension,
) -> Result<Proxy, ProxyError> {
    let base = settings.url.as_deref().map(address).transpose()?;
    let secret = settings.user_secret.as_ref();
    if secret.is_some_and(|secret| secret.expose().len() < SHORTEST_SECRET) {
        return Err(ProxyError::Secret);
    }
    let session = &extension.config()?.security.session;
    let proxy = Proxy(Arc::new(State {
        base,
        http: reqwest::Client::builder()
            // The client follows them, not Scafra.
            .redirect(Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .build()?,
        settings: (*settings).clone(),
        session_cookie: session.cookie.clone(),
        application: extension.application(),
        clock,
    }));
    if proxy.0.base.is_some() {
        let passing = proxy.clone();
        extension.share(Fallback::new(move |request| {
            let proxy = passing.clone();
            async move { proxy.pass(request).await }
        }));
    }
    Ok(proxy)
}

fn address(url: &str) -> Result<Url, ProxyError> {
    Url::parse(url)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
        .filter(|url| url.username().is_empty() && url.password().is_none())
        .filter(|url| url.query().is_none() && url.fragment().is_none())
        .ok_or(ProxyError::Url)
}

impl Proxy {
    /// Sends the request to the old system. A route can call it too, such as
    /// one that takes over only some of the requests.
    pub async fn pass(&self, request: Request) -> Response {
        let Some(base) = &self.0.base else {
            return AppError::NotFound.into_response();
        };
        let user = CurrentUser::current();
        if self.0.settings.only_users && user.is_none() {
            return AppError::Unauthorized(scafra::AuthenticationChallenge::bearer())
                .into_response();
        }
        if request.headers().contains_key(header::UPGRADE) {
            return Problem::new(501, "not_passed_on")
                .detail("web sockets are not passed on to the old system")
                .into_response();
        }
        let (mut parts, body) = request.into_parts();
        let client = parts
            .extensions
            .get::<ClientAddress>()
            .map(|client| ClientIp(client.0));
        let peer = parts.extensions.get::<ConnectInfo<SocketAddr>>();
        // Only a proxy that is trusted can say for whom it asks, so only then
        // are they different.
        let trusted = match (client, peer) {
            (Some(ClientIp(client)), Some(peer)) => client != peer.0.ip().to_canonical(),
            _ => false,
        };
        if !trusted {
            parts.headers.remove(PROTO);
        }
        let length = parts.headers.get(header::CONTENT_LENGTH).cloned();
        self.prepare(&mut parts.headers, &parts.uri, client, user.as_ref());

        // The host is always that of the setting, whatever the path is.
        let mut url = base.clone();
        let before = base.path().trim_end_matches('/');
        url.set_path(&format!("{before}{}", parts.uri.path()));
        // `/../admin` would leave the part of the old system that was chosen.
        let is_inside = url
            .path()
            .strip_prefix(before)
            .is_some_and(|rest| rest.starts_with('/'));
        if !is_inside {
            return AppError::NotFound.into_response();
        }
        url.set_query(parts.uri.query());
        let mut call = self
            .0
            .http
            .request(parts.method, url)
            .headers(parts.headers);
        if let Some(length) = length {
            // Without it, the body would arrive in chunks, which old servers
            // do not always read.
            call = call.header(header::CONTENT_LENGTH, length);
            call = call.body(reqwest::Body::wrap_stream(body.into_data_stream()));
        } else if !scafra::web::axum::body::HttpBody::is_end_stream(&body) {
            call = call.body(reqwest::Body::wrap_stream(body.into_data_stream()));
        }
        let limit = Duration::from_millis(self.0.settings.timeout_ms);
        match tokio::time::timeout(limit, call.send()).await {
            Ok(Ok(answer)) => answered(answer),
            Ok(Err(error)) => {
                tracing::warn!(error = %error.without_url(), "the old system does not answer");
                Problem::new(502, "old_system_unavailable").into_response()
            }
            Err(_) => {
                tracing::warn!("the old system was too slow");
                Problem::new(504, "old_system_too_slow").into_response()
            }
        }
    }

    fn prepare(
        &self,
        headers: &mut HeaderMap,
        uri: &scafra::web::axum::http::Uri,
        client: Option<ClientIp>,
        user: Option<&CurrentUser>,
    ) {
        remove_those_of_the_connection(headers);
        headers.remove(header::CONTENT_LENGTH);
        for name in ABOUT_THE_CLIENT {
            headers.remove(name);
        }
        headers.remove(USER_TOKEN);
        let secure = headers.get(PROTO).is_some_and(|proto| proto == "https")
            || uri.scheme() == Some(&Scheme::HTTPS);
        let host = headers.get(header::HOST).cloned();
        if !self.0.settings.keep_host {
            headers.remove(header::HOST);
        }
        let ip = client.and_then(|ClientIp(ip)| ip.to_string().parse().ok());
        // Without telemetry, that of the caller goes on as it is.
        let trace = tracecontext::traceparent()
            .and_then(|trace| trace.parse().ok())
            .or_else(|| headers.get("traceparent").cloned());
        let token = user.and_then(|user| self.token(user));
        let scheme = HeaderValue::from_static(if secure { "https" } else { "http" });
        for (name, value) in [
            (HeaderName::from_static("x-forwarded-for"), ip),
            (PROTO, Some(scheme)),
            (HeaderName::from_static("x-forwarded-host"), host),
            (HeaderName::from_static("traceparent"), trace),
            (USER_TOKEN, token),
        ] {
            headers.remove(&name);
            if let Some(value) = value {
                headers.insert(name, value);
            }
        }
        self.keep_session_here(headers);
    }

    /// Whoever has the cookie is the user, so nobody else gets it.
    fn keep_session_here(&self, headers: &mut HeaderMap) {
        let ours = &self.0.session_cookie;
        let is_ours = |cookie: &str| {
            let name = cookie.split('=').next().unwrap_or_default().trim();
            name == ours || name.strip_prefix("__Host-") == Some(ours)
        };
        let kept = headers
            .get_all(header::COOKIE)
            .iter()
            // A cookie that cannot be read cannot be checked either.
            .filter_map(|value| value.to_str().ok())
            .flat_map(|value| value.split(';'))
            .map(str::trim)
            .filter(|cookie| !cookie.is_empty() && !is_ours(cookie))
            .collect::<Vec<_>>()
            .join("; ");
        headers.remove(header::COOKIE);
        if let Some(value) = kept.parse().ok().filter(|_| !kept.is_empty()) {
            headers.insert(header::COOKIE, value);
        }
    }

    fn token(&self, user: &CurrentUser) -> Option<HeaderValue> {
        let secret = self.0.settings.user_secret.as_ref()?;
        let now = self.0.clock.unix_millis() / 1000;
        let claims = Claims {
            iss: self.0.application,
            sub: user.name()?,
            tenant: user.tenant(),
            roles: user.roles().collect(),
            iat: now,
            exp: now + TOKEN_SECONDS,
        };
        let key = EncodingKey::from_secret(secret.expose().as_bytes());
        let token = jsonwebtoken::encode(&Header::default(), &claims, &key).ok()?;
        let mut value = HeaderValue::from_str(&token).ok()?;
        value.set_sensitive(true);
        Some(value)
    }
}

fn remove_those_of_the_connection(headers: &mut HeaderMap) {
    // The header `Connection` names more of them.
    let named = headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .filter_map(|name| name.trim().parse().ok())
        .collect::<Vec<HeaderName>>();
    for name in named.iter().chain(&OF_THE_CONNECTION) {
        headers.remove(name);
    }
}

fn answered(answer: reqwest::Response) -> Response {
    let status = answer.status();
    let mut headers = answer.headers().clone();
    remove_those_of_the_connection(&mut headers);
    let body = answer
        .bytes_stream()
        .map_err(|error| std::io::Error::other(error.without_url()));
    let mut response = Response::new(Body::from_stream(body));
    *response.status_mut() = status;
    *response.headers_mut() = headers;
    response
}

scafra::module!();
