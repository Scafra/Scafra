//! Answers of the framework to clients that speak gRPC.
//!
//! They do not look at the status or the body of HTTP, so a request that was
//! refused before it reached its service gets the same answer in their words.

use axum::{
    body::Body,
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::Response,
};
use scafra_foundation::ProblemDetails;

/// The number of the gRPC status for a failure. `code` is that of the problem.
pub fn code(status: u16, code: &str) -> u8 {
    match (status, code) {
        // Invalid argument.
        (400 | 413 | 415 | 422, _) => 3,
        // Deadline exceeded.
        (504, _) => 4,
        // Not found. A path that no service has is `unimplemented`.
        (404, _) => 5,
        (405, _) => 12,
        // Aborted.
        (409, "stale_version") => 10,
        // Failed precondition.
        (409, "invalid_reference") | (412, _) => 9,
        // Already exists.
        (409, _) => 6,
        // Permission denied.
        (403, _) => 7,
        // Resource exhausted.
        (429, _) => 8,
        // Unavailable.
        (502 | 503, _) => 14,
        // Unauthenticated.
        (401, _) => 16,
        // Internal.
        _ => 13,
    }
}

pub(crate) fn is_grpc(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .is_some_and(|value| value.as_bytes().starts_with(b"application/grpc"))
}

/// The answer to a client that speaks gRPC.
pub(crate) fn translate(response: Response) -> Response {
    if response.status() == StatusCode::OK || is_grpc(response.headers()) {
        return response;
    }
    let status = response.status().as_u16();
    let problem = response.extensions().get::<ProblemDetails>();
    let name = problem.map_or("", |problem| &problem.code);
    let detail = problem.and_then(|problem| problem.detail.as_deref());
    let mut answer = Response::new(Body::empty());
    let headers = answer.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/grpc"),
    );
    headers.insert(
        "grpc-status",
        HeaderValue::from(u16::from(code(status, name))),
    );
    if let Some(Ok(detail)) = detail.map(|detail| encoded(detail).parse()) {
        headers.insert("grpc-message", detail);
    }
    if let Some(id) = response.headers().get("x-request-id") {
        headers.insert("x-request-id", id.clone());
    }
    answer
}

/// Percent encoding, as the protocol wants it.
fn encoded(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'%' | 0..0x20 | 0x7f.. => format!("%{byte:02X}"),
            _ => char::from(byte).to_string(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_message_fits_in_a_header() {
        assert_eq!(super::encoded("50% æ\n"), "50%25 %C3%A6%0A");
    }
}
