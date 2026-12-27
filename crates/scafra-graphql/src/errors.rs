use async_graphql::{Error, ErrorExtensionValues, ErrorExtensions, Response, ServerError};
use scafra::{
    foundation::ProblemDetails,
    web::axum::{http::StatusCode, response::IntoResponse},
};
use serde_json::json;

/// What a resolver returns. `?` takes every error that a route can answer.
pub type Answer<T> = Result<T, Failure>;

/// An error of a resolver, with what a client may know about it.
#[derive(Debug, Clone)]
pub struct Failure(ProblemDetails);

impl<E: IntoResponse> From<E> for Failure {
    fn from(error: E) -> Self {
        let response = error.into_response();
        let problem = response.extensions().get::<ProblemDetails>().cloned();
        Self(problem.unwrap_or_else(|| {
            let status = match response.status() {
                status if status.is_client_error() || status.is_server_error() => status,
                _ => StatusCode::INTERNAL_SERVER_ERROR,
            };
            let name = status.canonical_reason().unwrap_or("failed");
            ProblemDetails::new(status.as_u16(), name.to_lowercase().replace(' ', "_"))
        }))
    }
}

// `Failure` has no `Display`, because `async-graphql` would take that text.
impl From<Failure> for Error {
    fn from(Failure(problem): Failure) -> Self {
        let reason = || {
            let status = StatusCode::from_u16(problem.status).ok()?;
            status.canonical_reason()
        };
        let text = problem.detail.as_deref().or(problem.title.as_deref());
        let text = text.or_else(reason).unwrap_or("the request failed");
        Error::new(text).extend_with(|_, extensions| {
            extensions.set("code", problem.code.as_str());
            extensions.set("status", problem.status);
            if !problem.errors.is_empty() {
                let errors = problem.errors.iter().map(|error| {
                    json!({"field": error.field, "code": error.code, "message": error.message})
                });
                let errors = serde_json::Value::from_iter(errors);
                extensions.set(
                    "errors",
                    async_graphql::Value::from_json(errors).unwrap_or_default(),
                );
            }
        })
    }
}

/// Takes the text out of errors that nobody wrote for a client.
pub(crate) fn hide(mut response: Response) -> Response {
    for error in &mut response.errors {
        if is_internal(error) {
            tracing::error!(path = %path(error), "a GraphQL resolver failed");
            tracing::debug!(error = %error.message, "why it failed");
            let mut extensions = ErrorExtensionValues::default();
            extensions.set("code", "internal_error");
            extensions.set("status", 500);
            error.message = "Internal Server Error".to_owned();
            error.source = None;
            error.extensions = Some(extensions);
        }
    }
    response
}

/// `async-graphql` keeps the error that a text was made from. A text that is a
/// part of the program holds no secret.
fn is_internal(error: &ServerError) -> bool {
    let source = error.source.as_ref();
    source.is_some_and(|source| !source.is::<&'static str>())
}

fn path(error: &ServerError) -> String {
    let steps = error.path.iter().map(|step| match step {
        async_graphql::PathSegment::Field(name) => name.clone(),
        async_graphql::PathSegment::Index(index) => index.to_string(),
    });
    steps.collect::<Vec<_>>().join(".")
}
