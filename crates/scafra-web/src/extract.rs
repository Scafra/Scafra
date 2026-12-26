//! Extractors and responses with Scafra's error contract.

use axum::{
    body::{Body, Bytes},
    extract::{
        rejection::{BytesRejection, FailedToBufferBody},
        FromRequest, FromRequestParts, Request,
    },
    http::{header, request::Parts, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use scafra_foundation::{http_error::HttpError, FieldErrors, Validate};
use serde::{de::DeserializeOwned, Serialize};

use crate::{errors::error_response, problem::Problem, JsonBody};

macro_rules! wrapper {
    ($name:ident) => {
        impl<T> std::ops::Deref for $name<T> {
            type Target = T;

            fn deref(&self) -> &T {
                &self.0
            }
        }

        impl<T> std::ops::DerefMut for $name<T> {
            fn deref_mut(&mut self) -> &mut T {
                &mut self.0
            }
        }

        impl<T> From<T> for $name<T> {
            fn from(value: T) -> Self {
                Self(value)
            }
        }
    };
}

/// JSON in a request or a response.
#[derive(Debug, Clone, Copy, Default)]
pub struct Json<T>(pub T);
wrapper!(Json);

/// Parameters from the path, for example `/orders/{id}`.
#[derive(Debug, Clone, Copy, Default)]
pub struct Path<T>(pub T);
wrapper!(Path);

/// Parameters after `?`.
#[derive(Debug, Clone, Copy, Default)]
pub struct Query<T>(pub T);
wrapper!(Query);

/// Runs the rules of `#[derive(Validate)]` before the handler is called.
///
/// Wrap another extractor: `Valid(order): Valid<Json<CreateOrder>>`. The
/// response lists every invalid field.
pub struct Valid<E: ValidSource>(pub E::Value);

impl<E: ValidSource> std::fmt::Debug for Valid<E>
where
    E::Value: std::fmt::Debug,
{
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_tuple("Valid").field(&self.0).finish()
    }
}

/// An extractor that [`Valid`] can wrap.
pub trait ValidSource {
    /// What is checked.
    type Value;
}

/// `201 Created` with a JSON body.
#[derive(Debug, Clone)]
pub struct Created<T> {
    location: Option<axum::http::HeaderValue>,
    value: T,
}

impl<T> Created<T> {
    /// Answers 201 with this value.
    pub fn new(value: T) -> Self {
        Self {
            location: None,
            value,
        }
    }

    /// Adds the address of the new resource as `Location`.
    pub fn at(mut self, location: impl AsRef<str>) -> Self {
        self.location = location.as_ref().parse().ok();
        self
    }

    /// The value that is sent.
    pub fn into_value(self) -> T {
        self.value
    }
}

/// `204 No Content`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NoContent;

impl<T: Serialize> IntoResponse for Json<T> {
    fn into_response(self) -> Response {
        json_response(StatusCode::OK, &self.0)
    }
}

impl<T: Serialize> IntoResponse for Created<T> {
    fn into_response(self) -> Response {
        let mut response = json_response(StatusCode::CREATED, &self.value);
        if let (Some(location), true) = (self.location, response.status().is_success()) {
            response.headers_mut().insert(header::LOCATION, location);
        }
        response
    }
}

impl IntoResponse for NoContent {
    fn into_response(self) -> Response {
        StatusCode::NO_CONTENT.into_response()
    }
}

fn json_response(status: StatusCode, value: &impl Serialize) -> Response {
    match serde_json::to_vec(value) {
        Ok(body) => crate::written(status, "application/json", body),
        Err(_) => {
            scafra_foundation::error!(
                error_kind = "response_serialization",
                "a response could not be written as JSON"
            );
            error_response(HttpError::Internal)
        }
    }
}

/// An answer with room for the headers that every answer gets, so they are not
/// moved while they are added.
#[doc(hidden)]
pub fn written(status: StatusCode, content_type: &'static str, body: impl Into<Body>) -> Response {
    let mut headers = HeaderMap::with_capacity(12);
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    let mut response = Response::new(body.into());
    *response.status_mut() = status;
    *response.headers_mut() = headers;
    response
}

/// Reads a JSON body. Problems name the field and the expected type, but never
/// the value.
pub(crate) async fn read_json<T, S>(request: Request, state: &S) -> Result<T, Response>
where
    T: DeserializeOwned,
    S: Send + Sync,
{
    if !is_json(request.headers()) {
        return Err(error_response(HttpError::UnsupportedMediaType));
    }
    let bytes = Bytes::from_request(request, state)
        .await
        .map_err(|rejection| match rejection {
            BytesRejection::FailedToBufferBody(FailedToBufferBody::LengthLimitError(_)) => {
                error_response(HttpError::PayloadTooLarge)
            }
            // Body streams can carry the payload or transport diagnostics.
            _ => {
                scafra_foundation::error!(
                    error_kind = "request_body_error",
                    "request body could not be read"
                );
                error_response(HttpError::Internal)
            }
        })?;
    let mut deserializer = serde_json::Deserializer::from_slice(&bytes);
    let value = serde_path_to_error::deserialize(&mut deserializer).map_err(json_problem)?;
    deserializer
        .end()
        .map_err(|_| error_response(HttpError::InvalidJson))?;
    Ok(value)
}

fn json_problem(error: serde_path_to_error::Error<serde_json::Error>) -> Response {
    if error.inner().classify() != serde_json::error::Category::Data {
        return error_response(HttpError::InvalidJson);
    }
    let text = error.inner().to_string();
    let mut field = error.path().to_string();
    let mut errors = FieldErrors::new();
    let quoted = |prefix: &str| {
        text.strip_prefix(prefix)
            .and_then(|rest| rest.split('`').next())
            .map(str::to_owned)
    };
    if let Some(name) = quoted("missing field `") {
        field = join(&field, &name);
        errors.add(field, "required", "is required");
    } else if text.starts_with("unknown field `") {
        errors.add(field, "unknown_field", "is not accepted");
    } else {
        errors.add(field, "invalid_type", "has the wrong type or format");
    }
    let mut problem = HttpError::InvalidJsonData.problem();
    problem.errors = errors.0;
    Problem::from(problem).into_response()
}

fn join(path: &str, field: &str) -> String {
    if path.is_empty() || path == "." {
        field.to_owned()
    } else {
        format!("{path}.{field}")
    }
}

fn is_json(headers: &HeaderMap) -> bool {
    let Some(value) = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    let media = value
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    media == "application/json" || (media.starts_with("application/") && media.ends_with("+json"))
}

fn invalid_parameters(location: &'static str, field: Option<String>) -> Response {
    let mut errors = FieldErrors::new();
    errors.add(
        field.unwrap_or_else(|| location.to_owned()),
        "invalid_parameter",
        "is missing or has the wrong type",
    );
    Problem::from(errors).into_response()
}

impl<T: DeserializeOwned, S: Send + Sync> FromRequest<S> for Json<T> {
    type Rejection = Response;

    async fn from_request(request: Request, state: &S) -> Result<Self, Response> {
        read_json(request, state).await.map(Self)
    }
}

impl<T: DeserializeOwned + Send, S: Send + Sync> FromRequestParts<S> for Path<T> {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Response> {
        use axum::extract::{path::ErrorKind, rejection::PathRejection};

        axum::extract::Path::<T>::from_request_parts(parts, state)
            .await
            .map(|axum::extract::Path(value)| Self(value))
            .map_err(|rejection| match rejection {
                PathRejection::FailedToDeserializePathParams(error) => match error.kind() {
                    ErrorKind::ParseErrorAtKey { key, .. }
                    | ErrorKind::InvalidUtf8InPathParam { key }
                    | ErrorKind::DeserializeError { key, .. } => {
                        invalid_parameters("path", Some(key.clone()))
                    }
                    // The handler asks for something the route does not have.
                    ErrorKind::WrongNumberOfParameters { .. }
                    | ErrorKind::UnsupportedType { .. } => mismatched_path(),
                    _ => invalid_parameters("path", None),
                },
                _ => mismatched_path(),
            })
    }
}

fn mismatched_path() -> Response {
    scafra_foundation::error!(
        error_kind = "path_extractor",
        "the handler's Path type does not match its route"
    );
    error_response(HttpError::Internal)
}

impl<T: DeserializeOwned, S: Send + Sync> FromRequestParts<S> for Query<T> {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Response> {
        let query = parts.uri.query().unwrap_or_default();
        serde_path_to_error::deserialize(serde_urlencoded::Deserializer::new(
            form_urlencoded::parse(query.as_bytes()),
        ))
        .map(Self)
        .map_err(|error| {
            let text = error.inner().to_string();
            let missing = text
                .strip_prefix("missing field `")
                .and_then(|rest| rest.split('`').next())
                .map(str::to_owned);
            let path = error.path().to_string();
            invalid_parameters("query", missing.or((path != ".").then_some(path)))
        })
    }
}

// Axum asks for this error type.
#[allow(clippy::result_large_err)]
fn checked<T: Validate>(value: T) -> Result<T, Response> {
    match value.validate() {
        Ok(()) => Ok(value),
        Err(errors) => Err(Problem::from(errors).into_response()),
    }
}

macro_rules! valid_body {
    ($($source:ty),*) => {$(
        impl<T> ValidSource for $source {
            type Value = T;
        }

        impl<T, S> FromRequest<S> for Valid<$source>
        where
            T: DeserializeOwned + Validate,
            S: Send + Sync,
        {
            type Rejection = Response;

            async fn from_request(request: Request, state: &S) -> Result<Self, Response> {
                checked(read_json(request, state).await?).map(Self)
            }
        }
    )*};
}
valid_body!(Json<T>, JsonBody<T>, axum::Json<T>);

macro_rules! valid_parts {
    ($($source:ty => $extractor:ident),*) => {$(
        impl<T> ValidSource for $source {
            type Value = T;
        }

        impl<T, S> FromRequestParts<S> for Valid<$source>
        where
            T: DeserializeOwned + Validate + Send,
            S: Send + Sync,
        {
            type Rejection = Response;

            async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Response> {
                let $extractor(value) =
                    <$extractor<T> as FromRequestParts<S>>::from_request_parts(parts, state)
                        .await?;
                checked(value).map(Self)
            }
        }
    )*};
}
valid_parts!(
    Path<T> => Path,
    axum::extract::Path<T> => Path,
    Query<T> => Query,
    axum::extract::Query<T> => Query
);

#[cfg(feature = "openapi")]
mod descriptions {
    use scafra_openapi::{schemars::JsonSchema, ApiInput, ApiOutput, Operation};

    use super::*;

    macro_rules! input {
        ($($source:ty => $method:ident),*) => {$(
            impl<T: JsonSchema> ApiInput for $source {
                fn describe_input(operation: &mut Operation<'_>) {
                    operation.$method::<T>();
                }
            }
        )*};
    }
    input!(
        Json<T> => json_body,
        JsonBody<T> => json_body,
        Path<T> => path_parameters,
        Query<T> => query_parameters,
        Valid<Json<T>> => json_body,
        Valid<JsonBody<T>> => json_body,
        Valid<axum::Json<T>> => json_body,
        Valid<Path<T>> => path_parameters,
        Valid<axum::extract::Path<T>> => path_parameters,
        Valid<Query<T>> => query_parameters,
        Valid<axum::extract::Query<T>> => query_parameters
    );

    impl<T: JsonSchema> ApiOutput for Json<T> {
        fn describe_output(operation: &mut Operation<'_>) {
            operation.json_response::<T>(200, "OK");
        }
    }

    impl<T: JsonSchema> ApiOutput for Created<T> {
        fn describe_output(operation: &mut Operation<'_>) {
            operation.json_response::<T>(201, "Created");
        }
    }

    impl ApiOutput for NoContent {
        fn describe_output(operation: &mut Operation<'_>) {
            operation.empty_response(204, "No content");
        }
    }
}
