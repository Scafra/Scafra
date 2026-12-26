//! The reports of the application under `/actuator`.

use std::sync::Arc;

use axum::{
    body::Bytes,
    extract::{Extension, Path, Request},
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use scafra_foundation::{http_error::HttpError, report::Report};
use serde_json::{json, Value};

use crate::{
    routing::{ActuatorState, Trust},
    security,
};

type State = Extension<Arc<ActuatorState>>;

const INPUT_LIMIT: usize = 64 * 1024;

fn refused(status: StatusCode, detail: &str) -> Response {
    (
        status,
        Json(json!({"status": status.as_u16(), "detail": detail})),
    )
        .into_response()
}

/// Reports tell how the application is built, so they are closed unless
/// somebody is known to be allowed.
fn check(state: &ActuatorState, request: &Request, acts: bool) -> Result<(), Box<Response>> {
    if state.config.security.enabled {
        return match security::protected(request.headers(), &state.config) {
            Some(response) => Err(Box::new(response)),
            None => Ok(()),
        };
    }
    let trusted = match state.trust {
        Some(Trust::Network) => !acts,
        Some(Trust::Role(has_role)) => has_role(request.extensions(), &state.config.role),
        None => false,
    };
    if trusted {
        return Ok(());
    }
    Err(Box::new(refused(
        StatusCode::FORBIDDEN,
        "this needs the role in `actuator.role`, or the token in `actuator.security`",
    )))
}

fn reports(state: &ActuatorState) -> Vec<Report> {
    let mut reports = state
        .runtime
        .as_ref()
        .map(|runtime| runtime.reports())
        .unwrap_or_default();
    reports.retain(|report| {
        !report.is_only_for_development() && state.config.is_enabled(report.name())
    });
    reports
}

fn find(state: &ActuatorState, name: &str) -> Result<Report, Box<Response>> {
    reports(state)
        .into_iter()
        .find(|report| report.name() == name)
        .ok_or_else(|| Box::new(security::error_response(HttpError::NotFound)))
}

pub(crate) async fn index(Extension(state): State, request: Request) -> Response {
    if let Err(response) = check(&state, &request, false) {
        return *response;
    }
    let reports = reports(&state)
        .iter()
        .map(|report| {
            json!({
                "name": report.name(),
                "title": report.title(),
                "path": format!("/actuator/{}", report.name()),
                "actions": report.actions().iter().map(|action| action.name()).collect::<Vec<_>>(),
            })
        })
        .collect::<Vec<_>>();
    Json(json!({"endpoints": state.config.enabled_endpoints(), "reports": reports})).into_response()
}

pub(crate) async fn read(
    Extension(state): State,
    Path(name): Path<String>,
    request: Request,
) -> Response {
    if let Err(response) = check(&state, &request, false) {
        return *response;
    }
    match find(&state, &name) {
        Ok(report) => Json(report.read().await).into_response(),
        Err(response) => *response,
    }
}

pub(crate) async fn act(
    Extension(state): State,
    Path((name, action)): Path<(String, String)>,
    request: Request,
) -> Response {
    if let Err(response) = check(&state, &request, true) {
        return *response;
    }
    let report = match find(&state, &name) {
        Ok(report) => report,
        Err(response) => return *response,
    };
    let Some(action) = report
        .actions()
        .iter()
        .find(|candidate| candidate.name() == action)
    else {
        return security::error_response(HttpError::NotFound);
    };
    let body: Bytes = match axum::body::to_bytes(request.into_body(), INPUT_LIMIT).await {
        Ok(body) => body,
        Err(_) => return refused(StatusCode::PAYLOAD_TOO_LARGE, "the input is too large"),
    };
    let input = if body.is_empty() {
        Value::Null
    } else {
        match serde_json::from_slice(&body) {
            Ok(input) => input,
            Err(_) => return refused(StatusCode::BAD_REQUEST, "the input must be JSON"),
        }
    };
    // Everything that changes a running application leaves a trace.
    tracing::info!(
        target: "scafra::audit",
        kind = "actuator_action",
        report = report.name(),
        action = action.name(),
        "an action was used"
    );
    match action.run(input).await {
        Ok(answer) => Json(answer).into_response(),
        Err(problem) => refused(StatusCode::UNPROCESSABLE_ENTITY, &problem),
    }
}
