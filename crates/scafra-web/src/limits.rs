//! Streaming request ceilings. No body is read ahead or buffered here.
use axum::{
    body::{Body, Bytes},
    extract::Request,
    middleware::{from_fn, Next},
    response::Response,
    Router,
};
use http_body::{Body as HttpBody, Frame, SizeHint};
use http_body_util::{LengthLimitError, Limited};
use scafra_foundation::http_error::HttpError;
use std::{
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    task::{Context, Poll},
    time::Duration,
};

pin_project_lite::pin_project! {
    struct ObservedLimit {
        #[pin]
        inner: Option<Limited<Body>>,
        exceeded: Arc<AtomicBool>,
    }
}
impl HttpBody for ObservedLimit {
    type Data = Bytes;
    type Error = axum::BoxError;
    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
        let mut this = self.project();
        let Some(inner) = this.inner.as_mut().as_pin_mut() else {
            return Poll::Ready(None);
        };
        let frame = inner.poll_frame(cx);
        if let Poll::Ready(Some(Err(error))) = &frame {
            if error.is::<LengthLimitError>() {
                this.exceeded.store(true, Ordering::Relaxed);
            }
            // Body errors are terminal. Release transport ownership immediately
            // even when application code keeps polling after a rejected frame.
            this.inner.set(None);
        }
        frame
    }
    fn is_end_stream(&self) -> bool {
        self.inner.as_ref().is_none_or(HttpBody::is_end_stream)
    }
    fn size_hint(&self) -> SizeHint {
        self.inner
            .as_ref()
            .map(HttpBody::size_hint)
            .unwrap_or_else(|| SizeHint::with_exact(0))
    }
}
/// Adds a streaming ceiling to an Axum router, including raw body consumers.
/// Route-local ceilings can tighten but cannot remove an enclosing ceiling.
/// Unread bodies are not drained. Once response headers are sent, later body
/// errors terminate the stream and cannot change its status into HTTP 413.
pub fn with_request_body_limit(router: Router, limit: usize) -> Result<Router, crate::WebError> {
    validate_body_limit(limit)?;
    Ok(body_limit(router, limit))
}
pub(crate) fn validate_body_limit(limit: usize) -> Result<(), crate::WebError> {
    if !(1..=1_073_741_824).contains(&limit) {
        return Err(crate::WebError::Server(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "max_request_body_bytes must be between 1 and 1073741824 bytes",
        )));
    }
    Ok(())
}
pub(crate) fn body_limit(router: Router, limit: usize) -> Router {
    router.layer(from_fn(move |request: Request, next: Next| async move {
        match enclose(request, limit) {
            Ok((request, watch)) => judge(watch, next.run(request).await),
            Err(response) => response,
        }
    }))
}
/// The limits of routes that have their own, by method and path.
#[derive(Clone, Default)]
pub(crate) struct Exceptions(Arc<Vec<(&'static str, String, &'static crate::RouteLimits)>>);

impl Exceptions {
    pub(crate) fn of(routes: &[crate::RouteMetadata]) -> Self {
        let limits = inventory::iter::<crate::RouteLimits>()
            .filter(|limits| {
                routes.iter().any(|route| {
                    route.controller == limits.controller
                        && route.method == limits.method
                        && route.prefix == limits.prefix
                        && route.path == limits.path
                })
            })
            .map(|limits| {
                (
                    limits.method,
                    crate::join_paths(limits.prefix, limits.path),
                    limits,
                )
            });
        Self(Arc::new(limits.collect()))
    }

    pub(crate) fn find(&self, request: &Request) -> Option<&'static crate::RouteLimits> {
        if self.0.is_empty() {
            return None;
        }
        let path = request.extensions().get::<axum::extract::MatchedPath>()?;
        self.0
            .iter()
            .find(|(method, template, _)| {
                *method == request.method().as_str() && template == path.as_str()
            })
            .map(|(_, _, limits)| *limits)
    }
}

/// Set when a body was larger than it may be.
type Watch = Option<Arc<AtomicBool>>;

/// Puts a ceiling on the body of a request, or refuses the request when it
/// says itself that the body is too large.
#[allow(clippy::result_large_err)]
pub(crate) fn enclose(request: Request, limit: usize) -> Result<(Request, Watch), Response> {
    let declared = request
        .headers()
        .get(axum::http::header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok());
    if request.body().size_hint().lower() > limit as u64
        || declared.is_some_and(|length| length > limit as u64)
    {
        return Err(crate::errors::error_response(HttpError::PayloadTooLarge));
    }
    if request.body().is_end_stream() {
        return Ok((request, None));
    }
    let exceeded = Arc::new(AtomicBool::new(false));
    let watch = Some(Arc::clone(&exceeded));
    let request = request.map(|body| {
        Body::new(ObservedLimit {
            inner: Some(Limited::new(body, limit)),
            exceeded,
        })
    });
    Ok((request, watch))
}

/// The answer to a request, unless its body turned out to be too large.
pub(crate) fn judge(watch: Watch, response: Response) -> Response {
    if watch.is_some_and(|exceeded| exceeded.load(Ordering::Relaxed)) {
        crate::errors::error_response(HttpError::PayloadTooLarge)
    } else {
        response
    }
}

pin_project_lite::pin_project! {
    /// Gives up on an answer that takes too long.
    pub(crate) struct Before<F> {
        timeout: Option<Duration>,
        #[pin]
        timer: Option<tokio::time::Sleep>,
        #[pin]
        answer: F,
    }
}

pub(crate) fn before<F: Future<Output = Response>>(
    timeout: Option<Duration>,
    answer: F,
) -> Before<F> {
    Before {
        timeout,
        timer: None,
        answer,
    }
}

impl<F: Future<Output = Response>> Future for Before<F> {
    type Output = Response;

    fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Response> {
        let mut this = self.project();
        // The time counts when both are ready.
        if let Some(timer) = this.timer.as_mut().as_pin_mut() {
            if timer.poll(context).is_ready() {
                return Poll::Ready(crate::errors::error_response(HttpError::RequestTimeout));
            }
        }
        let response = this.answer.poll(context);
        // An answer that waits for nothing needs no timer.
        if let (Poll::Pending, Some(timeout)) = (&response, this.timeout.take()) {
            this.timer.set(Some(tokio::time::sleep(timeout)));
            if let Some(timer) = this.timer.as_mut().as_pin_mut() {
                // Asks to be woken.
                if timer.poll(context).is_ready() {
                    return Poll::Ready(crate::errors::error_response(HttpError::RequestTimeout));
                }
            }
        }
        response
    }
}
