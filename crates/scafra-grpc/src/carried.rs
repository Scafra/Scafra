//! A stream of a gRPC answer is for the user who asked for it.

use std::{
    pin::Pin,
    task::{Context, Poll},
};

use http_body::{Body, Frame, SizeHint};
use scafra::{
    foundation::carried::{Expired, RequestContext, Within},
    web::axum::{
        self,
        body::Bytes,
        extract::Request,
        http::{HeaderMap, HeaderValue},
        middleware::Next,
        response::Response,
    },
};

/// Takes the user and the tenant of the request to the body of the answer,
/// which the server reads after the method has returned. A stream ends with
/// `UNAUTHENTICATED` when the login runs out.
pub(crate) async fn carry(request: Request, next: Next) -> Response {
    let context = RequestContext::capture();
    let response = next.run(request).await;
    response.map(|body| {
        axum::body::Body::new(CarriedBody {
            body: context.within(body),
            ended: false,
        })
    })
}

struct CarriedBody {
    body: Within<axum::body::Body>,
    /// The trailers have been sent.
    ended: bool,
}

impl Body for CarriedBody {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, axum::Error>>> {
        let this = self.get_mut();
        if this.ended {
            return Poll::Ready(None);
        }
        match this.body.poll_with(context, Body::poll_frame) {
            Poll::Ready(Ok(frame)) => {
                let is_last = match &frame {
                    Some(Ok(frame)) => frame.is_trailers(),
                    _ => true,
                };
                this.ended = is_last;
                Poll::Ready(frame)
            }
            Poll::Ready(Err(Expired)) => {
                this.ended = true;
                Poll::Ready(Some(Ok(Frame::trailers(expired()))))
            }
            Poll::Pending => Poll::Pending,
        }
    }

    fn is_end_stream(&self) -> bool {
        self.ended || (!self.body.is_expired() && self.body.get_ref().is_end_stream())
    }

    /// Unknown: the body can end early, so an exact length would be wrong.
    fn size_hint(&self) -> SizeHint {
        SizeHint::default()
    }
}

/// `UNAUTHENTICATED`, as for a call without a login.
fn expired() -> HeaderMap {
    let mut trailers = HeaderMap::new();
    trailers.insert("grpc-status", HeaderValue::from_static("16"));
    trailers.insert(
        "grpc-message",
        HeaderValue::from_static("the%20login%20has%20expired"),
    );
    trailers
}

#[cfg(test)]
mod tests {
    use std::{
        sync::Arc,
        time::{Duration, SystemTime},
    };

    use http_body_util::BodyExt;
    use scafra::{
        clock::TestClock,
        foundation::{
            carried::{Carried, Carriers},
            current, AppRuntime,
        },
        web::axum::{routing::get, Router},
    };
    use tokio_stream::StreamExt;
    use tower::ServiceExt;

    use super::*;

    tokio::task_local! {
        /// A user, and when the login runs out.
        static LOGIN: (&'static str, SystemTime);
    }

    fn carry_login() -> Option<Carried> {
        let login = LOGIN.try_with(|login| *login).ok()?;
        let enter = move |work: &mut dyn FnMut()| LOGIN.sync_scope(login, work);
        Some(Carried::new(enter).until(Some(login.1)))
    }

    /// The name of the user, when the body is read.
    async fn stream() -> axum::body::Body {
        let names = tokio_stream::iter([()]).map(|()| {
            let name = LOGIN.try_with(|login| login.0).unwrap_or("nobody");
            Ok::<_, std::convert::Infallible>(Bytes::from(name))
        });
        axum::body::Body::from_stream(names.chain(tokio_stream::pending()))
    }

    #[tokio::test]
    async fn a_stream_knows_the_login_and_ends_with_it() {
        let application = Arc::new(AppRuntime::default());
        let clock = TestClock::new();
        application.set_clock(clock.clock());
        application.change::<Carriers>(|carriers| carriers.add("login", carry_login));
        let router = Router::new()
            .route("/", get(stream))
            .layer(axum::middleware::from_fn(carry));
        let ends = clock.now() + Duration::from_secs(60);
        let request = Request::new(axum::body::Body::empty());
        let answer = LOGIN.scope(("ada", ends), router.oneshot(request));
        let answer = current::within(Arc::clone(&application), answer).await;
        let mut body = answer.expect("an answer").into_body();

        let first = body.frame().await.expect("a frame").expect("data");
        assert_eq!(first.into_data().ok(), Some(Bytes::from("ada")));
        clock.advance(Duration::from_secs(60));
        let last = tokio::time::timeout(Duration::from_secs(10), body.frame()).await;
        let last = last.expect("the end").expect("a frame").expect("trailers");
        let trailers = last.into_trailers().expect("trailers");
        assert_eq!(
            trailers.get("grpc-status"),
            Some(&HeaderValue::from_static("16"))
        );
        assert!(body.frame().await.is_none());
        assert!(body.is_end_stream());
    }
}
