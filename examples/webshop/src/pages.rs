//! What every page needs.

use askama::Template;
use scafra::{
    prelude::*,
    web::axum::{
        extract::{FromRequestParts, Request},
        http::{header, request::Parts, HeaderValue},
        middleware::{self, Next},
        Router,
    },
};
use scafra_session::Session;
use scafra_views::View;

use crate::basket::Basket;

/// Only files of this application, and no scripts inside the pages.
const POLICY: &str = "default-src 'self'; img-src 'self' data:; form-action 'self'; \
                      frame-ancestors 'none'; base-uri 'none'; object-src 'none'";

#[derive(Template)]
#[template(path = "error.html")]
struct ErrorPage {
    frame: Frame,
    status: u16,
    text: &'static str,
}

/// A layer around the whole application: people get a page when something goes
/// wrong, and programs still get JSON.
pub fn for_people(router: Router) -> Router {
    router.layer(middleware::from_fn(show))
}

async fn show(request: Request, next: Next) -> Response {
    let headers = request.headers();
    let is_person = !headers.contains_key("hx-request")
        && headers
            .get(header::ACCEPT)
            .and_then(|accept| accept.to_str().ok())
            .is_some_and(|accept| accept.contains("text/html"));
    let mut response = next.run(request).await;
    let is = |kind: &str, response: &Response| {
        response
            .headers()
            .get(header::CONTENT_TYPE)
            .is_some_and(|value| value.as_bytes().starts_with(kind.as_bytes()))
    };
    let status = response.status();
    let failed = status.is_client_error() || status.is_server_error();
    if is_person && failed && !is("text/html", &response) {
        let text = match status.as_u16() {
            401 => "You need to sign in first.",
            403 => "You cannot see this page.",
            404 => "There is no such page.",
            429 => "That was too often. Wait a little, and try again.",
            400..=499 => "This did not work. Go back, and try again.",
            _ => "Something went wrong here. Try again in a little while.",
        };
        let page = ErrorPage {
            frame: Frame::default(),
            status: status.as_u16(),
            text,
        };
        response = View(page).with_status(status);
    }
    if is("text/html", &response) {
        let headers = response.headers_mut();
        headers
            .entry(header::CONTENT_SECURITY_POLICY)
            .or_insert(HeaderValue::from_static(POLICY));
        // The basket belongs to one person.
        headers
            .entry(header::CACHE_CONTROL)
            .or_insert(HeaderValue::from_static("no-store"));
    }
    response
}

/// A line for the next page that the person sees.
#[derive(Default)]
pub struct Message(Option<String>);

const MESSAGE: &str = "message";

impl Message {
    pub fn tell(session: &Session, text: &str) -> Result<()> {
        Ok(session.insert(MESSAGE, text)?)
    }

    /// For the templates.
    pub fn text(&self) -> Option<&str> {
        self.0.as_deref()
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Message {
    type Rejection = <Session as FromRequestParts<S>>::Rejection;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let session = Session::from_request_parts(parts, state).await?;
        Ok(Self(session.take(MESSAGE)))
    }
}

/// What the top of every page shows.
#[derive(Default)]
pub struct Frame {
    pub count: i64,
    pub message: Message,
}

impl<S: Send + Sync> FromRequestParts<S> for Frame {
    type Rejection = <Session as FromRequestParts<S>>::Rejection;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let session = Session::from_request_parts(parts, state).await?;
        let count = Basket::of(&session).count();
        let message = Message::from_request_parts(parts, state).await?;
        Ok(Self { count, message })
    }
}
