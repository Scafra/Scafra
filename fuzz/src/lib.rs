//! The application that the targets attack, as people make one.
use std::{convert::Infallible, sync::OnceLock};

use axum::{
    body::Body,
    http::{header, HeaderMap, Request},
    response::Response,
    routing::{any, get, post},
    Router,
};
use scafra::web::{
    self, __private::route_guard, AuthorizationMode, AuthorizationPolicy, Download, Multipart,
    RouteAuthorizationMetadata, RouterOptions,
};
use tokio::runtime::Runtime;
use tower::ServiceExt;

/// Signs the tokens. It is known here only.
pub const SECRET: &str = "f3c1b7a90d5e4c2f8b6a7d1e0c9f3a5b2d8e6f4a1c7b9d0e5f2a8c6b4d1e7f30";

/// A handler that needs a login has this header in its answer.
pub const INSIDE: &str = "x-inside";

fn guarded(path: &'static str, roles: &'static [&'static [&'static str]]) -> RouteAuthorizationMetadata {
    RouteAuthorizationMetadata {
        controller: "Fuzz",
        method: "GET",
        prefix: "",
        path,
        controller_policy: AuthorizationPolicy::inherit(),
        route_policy: AuthorizationPolicy {
            mode: AuthorizationMode::Protected,
            role_groups: roles,
            required_scopes: &[],
        },
    }
}

async fn inside() -> ([(&'static str, &'static str); 1], &'static str) {
    ([(INSIDE, "yes")], "for users")
}

/// Reads every part, and answers with a file that has the name of the last.
async fn receive(mut form: Multipart) -> Result<Download, web::AppError> {
    let mut name = String::from("nothing");
    while let Some(mut part) = form.next().await? {
        if let Some(given) = part.file_name() {
            name = given.to_owned();
        }
        let _ = (part.name().len(), part.content_type().map(str::len));
        while part.chunk().await?.is_some() {}
    }
    Ok(Download::reader(&b"ok"[..]).name(name))
}

fn application() -> Router {
    let routes = Router::new()
        .route(
            "/orders/{id}",
            get(inside).layer(route_guard(guarded("/orders/{id}", &[]))),
        )
        .route(
            "/admin/{*rest}",
            any(inside).layer(route_guard(guarded("/admin/{*rest}", &[&["admin"]]))),
        )
        .route("/forms", post(receive));
    let mut options = RouterOptions::default();
    options.security.enabled = true;
    options.security.permit_all = vec!["/forms".to_owned()];
    options.security.jwt.enabled = true;
    options.security.jwt.secret = Some(SECRET.into());
    options.max_request_body_bytes = 64 * 1024;
    web::finish_managed_router(routes, &[], &options).expect("the application is valid")
        .into_router()
}

fn error_free(answer: &Response) {
    assert!(
        !answer.status().is_server_error(),
        "{} for something that a client sent",
        answer.status()
    );
}

/// Sends a request. No request may be answered with an error of the server.
pub fn send(request: Request<Body>) -> HeaderMap {
    static APPLICATION: OnceLock<(Runtime, Router)> = OnceLock::new();
    let (runtime, router) = APPLICATION.get_or_init(|| {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a runtime");
        let router = runtime.block_on(async { application() });
        (runtime, router)
    });
    runtime.block_on(async {
        let answer: Result<Response, Infallible> = router.clone().oneshot(request).await;
        let answer = answer.unwrap_or_else(|never| match never {});
        error_free(&answer);
        let (parts, body) = answer.into_parts();
        axum::body::to_bytes(body, 1024 * 1024)
            .await
            .expect("the whole answer");
        parts.headers
    })
}

/// Whether a handler ran that needs a login.
pub fn enters(path: &str, authorization: &[u8]) -> bool {
    let Ok(request) = Request::get(path)
        .header(header::AUTHORIZATION, authorization)
        .body(Body::empty())
    else {
        return false;
    };
    send(request).contains_key(INSIDE)
}
