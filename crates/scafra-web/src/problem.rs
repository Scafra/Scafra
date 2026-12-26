use std::fmt;

use axum::{
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    Extension,
};
use scafra_foundation::{FieldErrors, ProblemDetails};
use serde_json::{json, Map, Value};

/// A failure that is described to the client.
///
/// ```
/// use scafra_web::Problem;
///
/// let problem = Problem::new(409, "order_closed").detail("The order is closed.");
/// assert_eq!(problem.status(), 409);
/// ```
///
/// Everything in it is public. Put internal causes in the log instead.
#[derive(Clone, PartialEq, Eq)]
pub struct Problem(Box<ProblemDetails>);

impl fmt::Debug for Problem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.0, formatter)
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} ({})", self.0.code, self.0.status)
    }
}

impl std::error::Error for Problem {}

impl Problem {
    /// `status` outside 400 to 599 becomes 500. `code` is a stable name.
    pub fn new(status: u16, code: impl Into<String>) -> Self {
        let status = if (400..600).contains(&status) {
            status
        } else {
            500
        };
        Self(Box::new(ProblemDetails::new(status, code)))
    }

    /// A short text that is the same each time.
    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.0.title = Some(title.into());
        self
    }

    /// What happened this time, for people.
    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.0.detail = Some(detail.into());
        self
    }

    /// A URI that documents this kind of problem.
    pub fn type_uri(mut self, uri: impl Into<String>) -> Self {
        self.0.type_uri = Some(uri.into());
        self
    }

    /// The status of the answer.
    pub fn status(&self) -> u16 {
        self.0.status
    }

    /// The stable code.
    pub fn code(&self) -> &str {
        &self.0.code
    }
}

impl From<FieldErrors> for Problem {
    fn from(errors: FieldErrors) -> Self {
        Self(Box::new(ProblemDetails {
            detail: Some("request validation failed".to_owned()),
            errors: errors.0,
            ..ProblemDetails::new(400, "validation_error")
        }))
    }
}

impl From<ProblemDetails> for Problem {
    fn from(details: ProblemDetails) -> Self {
        Self(Box::new(details))
    }
}

impl From<Problem> for crate::AppError {
    fn from(problem: Problem) -> Self {
        Self::Problem(problem)
    }
}

impl From<FieldErrors> for crate::AppError {
    fn from(errors: FieldErrors) -> Self {
        Self::Problem(errors.into())
    }
}

impl IntoResponse for Problem {
    fn into_response(self) -> Response {
        let status = status(self.0.status);
        // The plain form is used by routers without problem details. The
        // outermost middleware replaces it when they are selected.
        let body = legacy_body(&self.0);
        (status, Extension(*self.0), axum::Json(body)).into_response()
    }
}

fn status(status: u16) -> StatusCode {
    StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR)
}

/// Exactly the two fields of Scafra 0.1.
fn legacy_body(problem: &ProblemDetails) -> Value {
    let mut body = Map::new();
    body.insert("code".to_owned(), json!(problem.code));
    body.insert(
        "message".to_owned(),
        json!(problem.detail.as_deref().unwrap_or(&problem.code)),
    );
    Value::Object(body)
}

/// Writes problem details with the trace id of the request.
pub(crate) fn render(problem: &ProblemDetails, trace_id: &str) -> Vec<u8> {
    let mut body = Map::new();
    let mut set = |name: &str, value: Value| {
        body.insert(name.to_owned(), value);
    };
    set(
        "type",
        json!(problem.type_uri.as_deref().unwrap_or("about:blank")),
    );
    set(
        "title",
        json!(problem.title.as_deref().unwrap_or_else(|| {
            status(problem.status)
                .canonical_reason()
                .unwrap_or("Request failed")
        })),
    );
    set("status", json!(problem.status));
    if let Some(detail) = &problem.detail {
        set("detail", json!(detail));
    }
    set("code", json!(problem.code));
    set("traceId", json!(trace_id));
    if !problem.errors.is_empty() {
        set("errors", json!(problem.errors));
    }
    Value::Object(body).to_string().into_bytes()
}

/// Replaces an error body with problem details. A response the application
/// wrote itself is left alone.
pub(crate) fn rewrite(response: Response, trace_id: &str) -> Response {
    let failed = response.status().is_client_error() || response.status().is_server_error();
    if !failed && response.extensions().get::<ProblemDetails>().is_none() {
        return response;
    }
    let (mut parts, body) = response.into_parts();
    let problem = match parts.extensions.remove::<ProblemDetails>() {
        Some(problem) => problem,
        None => {
            let empty = http_body::Body::size_hint(&body).exact() == Some(0)
                && !parts.headers.contains_key(header::CONTENT_TYPE);
            if !empty {
                return Response::from_parts(parts, body);
            }
            ProblemDetails::new(parts.status.as_u16(), code_for(parts.status))
        }
    };
    let bytes = render(&problem, trace_id);
    parts.headers.remove(header::CONTENT_ENCODING);
    parts
        .headers
        .insert(header::CONTENT_LENGTH, HeaderValue::from(bytes.len()));
    parts.headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/problem+json"),
    );
    Response::from_parts(parts, bytes.into())
}

fn code_for(status: StatusCode) -> String {
    status.canonical_reason().map_or_else(
        || format!("http_{}", status.as_u16()),
        |reason| {
            reason
                .to_ascii_lowercase()
                .replace(|character: char| !character.is_ascii_alphanumeric(), "_")
        },
    )
}
