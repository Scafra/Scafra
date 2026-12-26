#![forbid(unsafe_code)]
#![warn(missing_docs)]
//! Pages that show what an application does while it is developed: routes,
//! components, configuration, requests with their SQL, jobs and mail.
//!
//! Every report of the application is a page, so extensions add theirs with
//! `Extension::report`.
//!
//! The pages answer only this computer. A request must come from a loopback
//! address and ask for a loopback name, so a web site cannot reach them through
//! a DNS name of its own, and an action must come from the page itself.

use std::{net::SocketAddr, sync::Arc};

use axum::{
    extract::{ConnectInfo, Path, Request, State},
    http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode},
    middleware::{from_fn, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use scafra_foundation::{
    report::{Input, Report},
    AppRuntime,
};
use serde_json::{json, Value};

/// Where the pages are.
pub const PATH: &str = "/_scafra";

/// Sent by the page with every action. A form on another site cannot send it.
const FROM_PAGE: HeaderName = HeaderName::from_static("x-scafra-dev");

type App = State<Arc<AppRuntime>>;

/// The pages, below [`PATH`]. Every request needs a `ConnectInfo<SocketAddr>`.
pub fn router(runtime: Arc<AppRuntime>) -> Router {
    let pages = Router::new()
        .route("/", get(|| async { Html(include_str!("page.html")) }))
        .route(
            "/page.js",
            get(|| async { text("text/javascript", include_str!("page.js")) }),
        )
        .route(
            "/page.css",
            get(|| async { text("text/css", include_str!("page.css")) }),
        )
        .route("/api", get(overview))
        .route("/api/{report}", get(read))
        .route("/api/{report}/{action}", post(act))
        .with_state(runtime);
    Router::new()
        .nest(PATH, pages.clone())
        .route(
            &format!("{PATH}/"),
            get(|| async { Html(include_str!("page.html")) }),
        )
        .layer(from_fn(only_here))
}

fn text(kind: &'static str, content: &'static str) -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, format!("{kind}; charset=utf-8"))],
        content,
    )
}

fn refused(status: StatusCode, reason: &str) -> Response {
    (status, Json(json!({"detail": reason}))).into_response()
}

/// `localhost:8080`, `127.0.0.1` or `[::1]:8080`.
fn is_local_name(host: &str) -> bool {
    let name = match host.strip_prefix('[') {
        Some(rest) => rest.split(']').next().unwrap_or_default(),
        None => host.split(':').next().unwrap_or_default(),
    };
    name.eq_ignore_ascii_case("localhost")
        || name.to_ascii_lowercase().ends_with(".localhost")
        || name
            .parse::<std::net::IpAddr>()
            .is_ok_and(|address| address.is_loopback())
}

fn asks_for_this_computer(request: &Request) -> bool {
    let named = request
        .headers()
        .get(header::HOST)
        .and_then(|host| host.to_str().ok())
        .or_else(|| {
            request
                .uri()
                .authority()
                .map(|authority| authority.as_str())
        });
    named.is_some_and(is_local_name)
}

/// What a proxy adds. With one of them the peer says nothing about the person.
fn was_forwarded(headers: &HeaderMap) -> bool {
    ["forwarded", "x-forwarded-for", "x-real-ip"]
        .iter()
        .any(|name| headers.contains_key(*name))
}

async fn only_here(request: Request, next: Next) -> Response {
    let from_here = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .is_some_and(|ConnectInfo(address)| address.ip().to_canonical().is_loopback());
    if !from_here || !asks_for_this_computer(&request) || was_forwarded(request.headers()) {
        return refused(
            StatusCode::FORBIDDEN,
            "the Dev UI answers only http://localhost on the computer where the application runs",
        );
    }
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    for (name, value) in [
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; \
             connect-src 'self'; img-src data:; frame-src 'self'; frame-ancestors 'none'; \
             base-uri 'none'; form-action 'none'",
        ),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::CACHE_CONTROL, "no-store"),
        (
            HeaderName::from_static("cross-origin-resource-policy"),
            "same-origin",
        ),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    response
}

async fn overview(State(runtime): App) -> Json<Value> {
    let mut checks = Vec::new();
    for (name, check) in runtime.health_checks() {
        checks.push(json!({"name": name, "up": check().await}));
    }
    let info = runtime.info();
    Json(json!({
        "name": info.map(|info| info.name),
        "version": info.map(|info| info.version),
        "commit": info.and_then(|info| info.commit),
        "builtAt": info.and_then(|info| info.built_at),
        "health": checks,
        "reports": runtime.reports().iter().map(describe).collect::<Vec<_>>(),
    }))
}

fn describe(report: &Report) -> Value {
    let actions = report.actions().iter().filter_map(|action| {
        let (input, field, text) = match action.input() {
            Input::None => ("none", None, None),
            Input::Row(field) => ("row", Some(&**field), None),
            Input::Text(field) => ("text", Some(&**field), None),
            Input::RowText(field, text) => ("row", Some(&**field), Some(&**text)),
            // The page does not know how to ask for it.
            _ => return None,
        };
        Some(json!({"name": action.name(), "title": action.title(), "input": input, "field": field, "text": text}))
    });
    json!({
        "name": report.name(),
        "title": report.title(),
        "actions": actions.collect::<Vec<_>>(),
    })
}

async fn read(State(runtime): App, Path(name): Path<String>) -> Response {
    match runtime.report(&name) {
        Some(report) => Json(report.read().await).into_response(),
        None => refused(StatusCode::NOT_FOUND, "there is no such report"),
    }
}

async fn act(
    State(runtime): App,
    Path((name, action)): Path<(String, String)>,
    headers: HeaderMap,
    Json(input): Json<Value>,
) -> Response {
    if !headers.contains_key(FROM_PAGE) {
        return refused(StatusCode::FORBIDDEN, "actions come from the Dev UI itself");
    }
    let report = runtime.report(&name);
    let action = report
        .iter()
        .flat_map(Report::actions)
        .find(|candidate| candidate.name() == action);
    match action {
        Some(action) => match action.run(input).await {
            Ok(answer) => Json(answer).into_response(),
            Err(problem) => refused(StatusCode::UNPROCESSABLE_ENTITY, &problem),
        },
        None => refused(StatusCode::NOT_FOUND, "there is no such action"),
    }
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use tower::ServiceExt;

    use super::*;

    async fn ask(peer: &str, host: &str, change: impl FnOnce(&mut Request)) -> StatusCode {
        let runtime = Arc::new(AppRuntime::default());
        runtime.add_report(
            Report::new("lamp", "Lamp", || async { json!({"on": false}) }).action(
                "press",
                "Press",
                |_| async { Ok(json!({"on": true})) },
            ),
        );
        let mut request = Request::builder()
            .uri("/_scafra/api/lamp")
            .header(header::HOST, host)
            .extension(ConnectInfo(peer.parse::<SocketAddr>().unwrap()))
            .body(Body::empty())
            .unwrap();
        change(&mut request);
        router(runtime).oneshot(request).await.unwrap().status()
    }

    #[tokio::test]
    async fn only_this_computer_gets_an_answer() {
        for (peer, host) in [
            ("127.0.0.1:5000", "localhost:8080"),
            ("127.0.0.1:5000", "127.0.0.1:8080"),
            ("[::1]:5000", "[::1]:8080"),
            ("[::ffff:127.0.0.1]:5000", "shop.localhost"),
        ] {
            assert_eq!(
                ask(peer, host, |_| ()).await,
                StatusCode::OK,
                "{peer} {host}"
            );
        }
        for (peer, host) in [
            ("192.168.1.20:5000", "localhost:8080"),
            ("127.0.0.1:5000", "evil.example:8080"),
            ("127.0.0.1:5000", "localhost.evil.example"),
            ("127.0.0.1:5000", "192.168.1.20"),
        ] {
            let status = ask(peer, host, |_| ()).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{peer} {host}");
        }
        let forwarded = |request: &mut Request| {
            let value = HeaderValue::from_static("203.0.113.9");
            request.headers_mut().insert("x-forwarded-for", value);
        };
        let status = ask("127.0.0.1:5000", "localhost", forwarded).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let unknown = |request: &mut Request| {
            request.extensions_mut().remove::<ConnectInfo<SocketAddr>>();
        };
        let status = ask("127.0.0.1:5000", "localhost", unknown).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn actions_need_the_header_of_the_page() {
        let press = |from_page: bool| {
            move |request: &mut Request| {
                *request.method_mut() = axum::http::Method::POST;
                *request.uri_mut() = "/_scafra/api/lamp/press".parse().unwrap();
                *request.body_mut() = Body::from("{}");
                let headers = request.headers_mut();
                headers.insert(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/json"),
                );
                if from_page {
                    headers.insert(FROM_PAGE, HeaderValue::from_static("1"));
                }
            }
        };
        let status = ask("127.0.0.1:5000", "localhost", press(false)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let status = ask("127.0.0.1:5000", "localhost", press(true)).await;
        assert_eq!(status, StatusCode::OK);
    }
}
