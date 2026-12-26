use std::convert::Infallible;

use axum::{
    extract::FromRequestParts,
    http::{request::Parts, HeaderMap, HeaderName, HeaderValue, StatusCode},
    response::{IntoResponse, Redirect, Response},
};

/// What HTMX says about a request. Take it as an argument of a route.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Htmx {
    partial: bool,
    from_htmx: bool,
    target: Option<String>,
    trigger: Option<String>,
}

impl Htmx {
    fn read(headers: &HeaderMap) -> Self {
        let text = |name: &str| {
            headers
                .get(name)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned)
        };
        let is = |name: &str| headers.get(name).is_some_and(|value| value == "true");
        let from_htmx = is("hx-request");
        Self {
            from_htmx,
            partial: from_htmx && !is("hx-boosted") && !is("hx-history-restore-request"),
            target: text("hx-target"),
            trigger: text("hx-trigger"),
        }
    }

    /// Whether the answer replaces a part of the page. A browser that opens
    /// the address itself, and a link with `hx-boost`, want the whole page.
    pub fn wants_part(&self) -> bool {
        self.partial
    }

    /// The `id` of the element that the answer replaces.
    pub fn target(&self) -> Option<&str> {
        self.target.as_deref()
    }

    /// The `id` of the element that was used.
    pub fn trigger(&self) -> Option<&str> {
        self.trigger.as_deref()
    }

    /// Sends the browser to another page. HTMX would otherwise put that page
    /// inside this one.
    pub fn redirect(&self, address: &str) -> Response {
        if self.from_htmx {
            if let Ok(address) = HeaderValue::from_str(address) {
                let header = HeaderName::from_static("hx-redirect");
                return (StatusCode::NO_CONTENT, [(header, address)]).into_response();
            }
        }
        Redirect::to(address).into_response()
    }

    /// Lets the page hear of something, as in `hx-trigger="order-paid from:body"`.
    /// The name is one word.
    pub fn announce(&self, event: &'static str, answer: impl IntoResponse) -> Response {
        let mut response = answer.into_response();
        if let Ok(event) = HeaderValue::from_str(event) {
            response
                .headers_mut()
                .insert(HeaderName::from_static("hx-trigger"), event);
        }
        response
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Htmx {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Infallible> {
        Ok(Self::read(&parts.headers))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn htmx(headers: &[(&'static str, &'static str)]) -> Htmx {
        let headers = headers
            .iter()
            .map(|(name, value)| {
                (
                    HeaderName::from_static(name),
                    HeaderValue::from_static(value),
                )
            })
            .collect();
        Htmx::read(&headers)
    }

    #[test]
    fn only_a_request_for_a_part_gets_one() {
        assert!(!htmx(&[]).wants_part());
        let part = htmx(&[("hx-request", "true"), ("hx-target", "rows")]);
        assert!(part.wants_part());
        assert_eq!(part.target(), Some("rows"));
        assert!(!htmx(&[("hx-request", "true"), ("hx-boosted", "true")]).wants_part());
    }

    #[test]
    fn a_redirect_leaves_the_page_that_htmx_works_on() {
        let answer = htmx(&[("hx-request", "true")]).redirect("/orders");
        assert_eq!(answer.headers()["hx-redirect"], "/orders");
        let answer = htmx(&[]).redirect("/orders");
        assert_eq!(answer.status(), StatusCode::SEE_OTHER);
    }
}
