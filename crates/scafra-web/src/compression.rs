//! Smaller answers for clients that can read them.

use std::{convert::Infallible, future::ready};

use axum::{
    body::Body,
    extract::Request,
    http::{header, HeaderMap, HeaderValue},
    response::Response,
};
use futures_util::FutureExt;
use tower::{service_fn, ServiceExt};
use tower_http::compression::{
    predicate::{DefaultPredicate, Predicate},
    Compression,
};

/// What the client said that it can read.
pub(crate) struct Encodings(Vec<HeaderValue>);

impl Encodings {
    pub(crate) fn of(headers: &HeaderMap) -> Self {
        let accepted = headers.get_all(header::ACCEPT_ENCODING);
        Self(accepted.iter().cloned().collect())
    }

    /// Most answers are too small, or are asked for by programs that want them
    /// as they are. The machinery for the others takes 6 kB for each answer.
    pub(crate) fn apply(self, mut response: Response) -> Response {
        let headers = response.headers();
        if headers.contains_key(header::CONTENT_ENCODING)
            || headers.contains_key(header::CONTENT_RANGE)
            || !DefaultPredicate::new().should_compress(&response)
        {
            return response;
        }
        if !self.0.is_empty() {
            return self.compress(response);
        }
        // Caches must know that another client can get another form.
        let is_said = |value: &HeaderValue| {
            value
                .to_str()
                .is_ok_and(|value| value.to_ascii_lowercase().contains("accept-encoding"))
        };
        if !headers.get_all(header::VARY).iter().any(is_said) {
            let name = HeaderValue::from_static("accept-encoding");
            response.headers_mut().append(header::VARY, name);
        }
        response
    }

    fn compress(self, response: Response) -> Response {
        let mut request = Request::new(Body::empty());
        for value in self.0 {
            request.headers_mut().append(header::ACCEPT_ENCODING, value);
        }
        let mut response = Some(response);
        let answer = service_fn(move |_: Request| {
            ready(Ok::<_, Infallible>(response.take().unwrap_or_default()))
        });
        // Nothing in it waits.
        match Compression::new(answer).oneshot(request).now_or_never() {
            Some(Ok(response)) => response.map(Body::new),
            Some(Err(never)) => match never {},
            None => {
                crate::errors::error_response(scafra_foundation::http_error::HttpError::Internal)
            }
        }
    }
}
