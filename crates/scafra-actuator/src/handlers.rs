use crate::{health, routing::ActuatorState, security};
use axum::{
    extract::Extension,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde::Serialize;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, Serialize)]
struct HealthResponse {
    status: &'static str,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
struct InfoResponse {
    name: &'static str,
    version: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    commit: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    built_at: Option<&'static str>,
}

async fn evaluate(state: &ActuatorState) -> bool {
    if state
        .runtime
        .as_ref()
        .is_some_and(|runtime| !runtime.is_accepting())
    {
        return false;
    }
    if !state.health_selection_valid {
        return false;
    }
    health::evaluate(&state.health_registry, &state.config.health).await
}

pub(crate) async fn health(
    headers: HeaderMap,
    Extension(state): Extension<Arc<ActuatorState>>,
) -> Response {
    if let Some(response) = security::protected(&headers, &state.config) {
        return response;
    }
    health_response(evaluate(&state).await)
}

pub(crate) async fn liveness(
    headers: HeaderMap,
    Extension(state): Extension<Arc<ActuatorState>>,
) -> Response {
    if let Some(response) = security::protected(&headers, &state.config) {
        return response;
    }
    health_response(true)
}

/// The server accepts connections only after every `on_start` function has
/// finished, so an answer already means that startup is complete.
pub(crate) async fn started(
    headers: HeaderMap,
    Extension(state): Extension<Arc<ActuatorState>>,
) -> Response {
    if let Some(response) = security::protected(&headers, &state.config) {
        return response;
    }
    health_response(true)
}

pub(crate) async fn readiness(
    headers: HeaderMap,
    Extension(state): Extension<Arc<ActuatorState>>,
) -> Response {
    if let Some(response) = security::protected(&headers, &state.config) {
        return response;
    }
    health_response(evaluate(&state).await)
}

fn health_response(up: bool) -> Response {
    (
        if up {
            StatusCode::OK
        } else {
            StatusCode::SERVICE_UNAVAILABLE
        },
        Json(HealthResponse {
            status: if up { "UP" } else { "DOWN" },
        }),
    )
        .into_response()
}

pub(crate) async fn info(
    headers: HeaderMap,
    Extension(state): Extension<Arc<ActuatorState>>,
) -> Response {
    if let Some(response) = security::protected(&headers, &state.config) {
        return response;
    }
    // A router that was put together by hand does not know its application.
    let info = state.runtime.as_ref().and_then(|runtime| runtime.info());
    Json(InfoResponse {
        name: info.map_or("scafra", |info| info.name),
        version: info.map_or(env!("CARGO_PKG_VERSION"), |info| info.version),
        commit: info.and_then(|info| info.commit),
        built_at: info.and_then(|info| info.built_at),
    })
    .into_response()
}

pub(crate) async fn metrics(
    headers: HeaderMap,
    Extension(state): Extension<Arc<ActuatorState>>,
) -> Response {
    if let Some(response) = security::protected(&headers, &state.config) {
        return response;
    }
    let body = state.runtime.as_ref().map_or_else(
        || "# TYPE scafra_up gauge\nscafra_up 1\n".to_owned(),
        |runtime| runtime.metrics().render(),
    );
    (
        [(
            axum::http::header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )],
        body,
    )
        .into_response()
}
