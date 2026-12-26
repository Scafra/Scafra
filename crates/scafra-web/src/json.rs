use axum::{extract::FromRequest, response::Response};
use serde::de::DeserializeOwned;

/// A typed JSON request body with Scafra's stable rejection responses.
///
/// It is request-only. [`crate::Json`] has the same behavior and is also a
/// response.
#[derive(Debug, Clone, Copy, Default)]
pub struct JsonBody<T>(pub T);

impl<T> JsonBody<T> {
    /// Returns the deserialized request body.
    pub fn into_inner(self) -> T {
        self.0
    }
}

impl<T> From<T> for JsonBody<T> {
    fn from(value: T) -> Self {
        Self(value)
    }
}

impl<T, S> FromRequest<S> for JsonBody<T>
where
    T: DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = Response;

    async fn from_request(
        request: axum::extract::Request,
        state: &S,
    ) -> Result<Self, Self::Rejection> {
        crate::extract::read_json(request, state).await.map(Self)
    }
}
