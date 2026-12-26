//! `ETag`, and requests that depend on it.

use std::{
    fmt,
    future::Future,
    pin::Pin,
    task::{Context, Poll},
};

use axum::{
    body::{to_bytes, Body},
    extract::{FromRequestParts, OptionalFromRequestParts, Request},
    http::{header, request::Parts, HeaderMap, HeaderValue, Method, StatusCode},
    response::{IntoResponse, IntoResponseParts, Response, ResponseParts},
};
use sha2::{Digest, Sha256};

use crate::Problem;

/// Names one state of what a route answers with.
///
/// Put it before the answer, and `#[etag]` on the route, so that a client that
/// has the state already gets 304 without a body:
///
/// ```ignore
/// #[get("/products/{id}")]
/// #[etag]
/// async fn find(products: Arc<dyn Products>, Path(id): Path<i64>)
///     -> Result<(ETag, Json<Product>)>
/// {
///     let product = products.get(&id).await?;
///     Ok((ETag::version(product.version), Json(product)))
/// }
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ETag {
    weak: bool,
    tag: String,
}

impl ETag {
    /// From a number that changes with each change, such as a field with
    /// `#[version]`.
    pub fn version(version: impl fmt::Display) -> Self {
        // Quotes and control characters would end the value.
        let tag = version.to_string();
        let tag = tag
            .chars()
            .filter(|character| character.is_ascii_graphic() && *character != '"')
            .collect();
        Self { weak: false, tag }
    }

    /// From the content itself.
    pub fn of(content: impl AsRef<[u8]>) -> Self {
        let hash = Sha256::digest(content.as_ref());
        let tag = hash[..16]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        Self { weak: false, tag }
    }

    /// The same meaning, but not the same bytes, such as after compression.
    pub fn weak(mut self) -> Self {
        self.weak = true;
        self
    }

    fn read(headers: &HeaderMap) -> Option<Self> {
        Self::parse(headers.get(header::ETAG)?.to_str().ok()?).map(|(tag, _)| tag)
    }

    /// The first tag of a list, and what follows.
    fn parse(text: &str) -> Option<(Self, &str)> {
        let text = text.trim_start_matches([' ', '\t', ',']);
        let (weak, text) = match text.strip_prefix("W/") {
            Some(rest) => (true, rest),
            None => (false, text),
        };
        let (tag, rest) = text.strip_prefix('"')?.split_once('"')?;
        let tag = tag.to_owned();
        Some((Self { weak, tag }, rest))
    }

    fn is_in(&self, list: &str, matches: impl Fn(&Self, &Self) -> bool) -> bool {
        if list.trim() == "*" {
            return true;
        }
        let mut rest = list;
        while let Some((tag, after)) = Self::parse(rest) {
            if matches(self, &tag) {
                return true;
            }
            rest = after;
        }
        false
    }
}

impl fmt::Display for ETag {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let weak = if self.weak { "W/" } else { "" };
        write!(formatter, "{weak}\"{}\"", self.tag)
    }
}

impl IntoResponseParts for ETag {
    type Error = std::convert::Infallible;

    fn into_response_parts(self, mut parts: ResponseParts) -> Result<ResponseParts, Self::Error> {
        if let Ok(value) = HeaderValue::from_str(&self.to_string()) {
            parts.headers_mut().insert(header::ETAG, value);
        }
        Ok(parts)
    }
}

/// The header `If-Match`: the state that the client means to change. Two people
/// that change the same thing do not overwrite each other.
///
/// ```ignore
/// #[put("/products/{id}")]
/// async fn change(seen: IfMatch, ...) -> Result<...> {
///     let product = products.get(&id).await?;
///     seen.check(&ETag::version(product.version))?;
///     ...
/// }
/// ```
///
/// A request without the header is answered with 428. Take `Option<IfMatch>`
/// when it is not required.
#[derive(Debug, Clone)]
pub struct IfMatch(String);

impl IfMatch {
    /// 412 when the client has seen another state.
    pub fn check(&self, current: &ETag) -> Result<(), Problem> {
        let same = |left: &ETag, right: &ETag| !left.weak && left == right;
        if current.is_in(&self.0, same) {
            return Ok(());
        }
        Err(Problem::new(412, "precondition_failed")
            .title("Precondition Failed")
            .detail("it was changed in the meantime; read it again"))
    }
}

fn if_match(parts: &Parts) -> Option<IfMatch> {
    let values = parts.headers.get_all(header::IF_MATCH).iter();
    let values = values
        .filter_map(|value| value.to_str().ok())
        .collect::<Vec<_>>();
    (!values.is_empty()).then(|| IfMatch(values.join(",")))
}

impl<S: Sync> FromRequestParts<S> for IfMatch {
    type Rejection = Problem;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Problem> {
        if_match(parts).ok_or_else(|| {
            Problem::new(428, "precondition_required")
                .title("Precondition Required")
                .detail("send `If-Match` with the ETag of what you change")
        })
    }
}

impl<S: Sync> OptionalFromRequestParts<S> for IfMatch {
    type Rejection = Problem;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Option<Self>, Problem> {
        Ok(if_match(parts))
    }
}

/// `#[etag]`: answers with 304 when the client has the content already.
///
/// The `ETag` of the answer is used, and otherwise one is made from the body.
/// The function runs in both cases; what is saved is the transfer.
#[derive(Debug, Clone, Copy, Default)]
pub struct Conditional;

/// Longer answers are not held in memory to make a tag.
const MOST: usize = 4 << 20;

impl Conditional {
    async fn finish(wanted: Option<String>, response: Response) -> Response {
        if response.status() != StatusCode::OK {
            return response;
        }
        let (mut parts, body) = response.into_parts();
        let size = http_body::Body::size_hint(&body).exact();
        let (tag, body) = match ETag::read(&parts.headers) {
            Some(tag) => (tag, body),
            None if size.is_some_and(|size| size <= MOST as u64) => {
                let Ok(bytes) = to_bytes(body, MOST).await else {
                    return StatusCode::INTERNAL_SERVER_ERROR.into_response();
                };
                let tag = ETag::of(&bytes).weak();
                if let Ok(value) = HeaderValue::from_str(&tag.to_string()) {
                    parts.headers.insert(header::ETAG, value);
                }
                (tag, Body::from(bytes))
            }
            None => return Response::from_parts(parts, body),
        };
        let same = |left: &ETag, right: &ETag| left.tag == right.tag;
        if wanted.is_some_and(|wanted| tag.is_in(&wanted, same)) {
            parts.status = StatusCode::NOT_MODIFIED;
            parts.headers.remove(header::CONTENT_LENGTH);
            parts.headers.remove(header::CONTENT_TYPE);
            return Response::from_parts(parts, Body::empty());
        }
        Response::from_parts(parts, body)
    }
}

impl<S> tower::Layer<S> for Conditional {
    type Service = ConditionalAnswer<S>;

    fn layer(&self, inner: S) -> Self::Service {
        ConditionalAnswer(inner)
    }
}

/// Made by [`Conditional`].
#[derive(Debug, Clone)]
pub struct ConditionalAnswer<S>(S);

impl<S> tower::Service<Request> for ConditionalAnswer<S>
where
    S: tower::Service<Request, Response = Response>,
    S::Future: Send + 'static,
{
    type Response = Response;
    type Error = S::Error;
    type Future = Pin<Box<dyn Future<Output = Result<Response, S::Error>> + Send>>;

    fn poll_ready(&mut self, context: &mut Context<'_>) -> Poll<Result<(), S::Error>> {
        self.0.poll_ready(context)
    }

    fn call(&mut self, request: Request) -> Self::Future {
        let reads = matches!(*request.method(), Method::GET | Method::HEAD);
        let wanted = request.headers().get_all(header::IF_NONE_MATCH).iter();
        let wanted = wanted
            .filter_map(|value| value.to_str().ok())
            .collect::<Vec<_>>();
        let wanted = (!wanted.is_empty()).then(|| wanted.join(","));
        let answer = self.0.call(request);
        Box::pin(async move {
            let response = answer.await?;
            Ok(if reads {
                Conditional::finish(wanted, response).await
            } else {
                response
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_are_compared_as_http_says() {
        let tag = ETag::version(5);
        let weak = ETag::version(5).weak();
        let check = |header: &str, tag: &ETag| IfMatch(header.to_owned()).check(tag).is_ok();
        assert!(check("\"5\"", &tag));
        assert!(check("\"4\", \"a,b\",\"5\"", &tag));
        assert!(check("*", &tag));
        // A change needs exactly the same state.
        assert!(!check("W/\"5\"", &tag));
        assert!(!check("\"5\"", &weak));
        for wrong in ["", "5", "\"5", "\"a,5\"", "\"55\""] {
            assert!(!check(wrong, &tag), "{wrong}");
        }
        assert_eq!(ETag::version("a\"\r\nb").to_string(), "\"ab\"");
    }
}
