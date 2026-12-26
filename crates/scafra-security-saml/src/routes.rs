//! What the browser visits.
//!
//! The provider lets the browser send its answer with a form, and browsers send
//! no session cookie with a form from another site. So `/login/saml/callback`
//! only shows a page of the application, which sends the same form again, and
//! `/login/saml/complete` has the session and does the checks.

use scafra::{
    prelude::*,
    web::{
        axum::{
            http::{header, HeaderValue},
            response::Redirect,
            Form,
        },
        written,
    },
};
use scafra_session::Session;
use serde::Deserialize;

use crate::{
    metadata::{self, attribute},
    provider::{Pending, Saml, SamlError},
    SamlUsers,
};

/// Logins that have begun, such as in several tabs.
const PENDING: &str = "saml.pending";
const MOST_PENDING: usize = 5;

/// What `/login/saml` can be told.
#[derive(Debug, Deserialize)]
pub struct Begin {
    next: Option<String>,
}

/// What the provider sends back.
#[derive(Debug, Deserialize)]
pub struct Answer {
    #[serde(rename = "SAMLResponse")]
    response: String,
}

fn host(headers: &HeaderMap) -> Option<&str> {
    headers.get(header::HOST)?.to_str().ok()
}

/// The addresses of a login somewhere else.
#[controller("/login/saml", public)]
pub struct SamlRoutes {
    saml: Saml,
    users: Arc<dyn SamlUsers>,
    audit: Audit,
}

#[routes]
impl SamlRoutes {
    #[get("/")]
    async fn begin(
        &self,
        session: Session,
        headers: HeaderMap,
        Query(begin): Query<Begin>,
    ) -> Result<Redirect> {
        let next = begin.next.filter(|next| scafra_session::is_own_page(next));
        let next = next.unwrap_or_else(|| self.saml.settings().after_login.clone());
        let (address, pending) = self.saml.begin(host(&headers), next).await?;
        let mut all = session.get::<Vec<Pending>>(PENDING).unwrap_or_default();
        if all.len() >= MOST_PENDING {
            all.remove(0);
        }
        all.push(pending);
        session.insert(PENDING, all)?;
        Ok(Redirect::to(&address))
    }

    #[get("/metadata")]
    async fn metadata(&self, headers: HeaderMap) -> Result<Response> {
        let own = self.saml.own(host(&headers))?;
        let metadata = metadata::own(&own.entity, &own.answers_to);
        let kind = "application/samlmetadata+xml";
        Ok(written(StatusCode::OK, kind, metadata))
    }

    #[post("/callback")]
    async fn receive(&self, Form(answer): Form<Answer>) -> Response {
        let page = format!(
            include_str!("continue.html"),
            answer = attribute(&answer.response)
        );
        let mut response = written(StatusCode::OK, "text/html; charset=utf-8", page);
        let headers = response.headers_mut();
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        headers.insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(
                "default-src 'none'; script-src 'self'; form-action 'self'; \
                 frame-ancestors 'none'; base-uri 'none'",
            ),
        );
        response
    }

    #[get("/continue.js")]
    async fn script(&self) -> Response {
        written(
            StatusCode::OK,
            "text/javascript; charset=utf-8",
            "document.forms[0].submit();\n",
        )
    }

    #[post("/complete")]
    async fn complete(
        &self,
        session: Session,
        headers: HeaderMap,
        Form(answer): Form<Answer>,
    ) -> Result<Redirect> {
        let mut all = session.get::<Vec<Pending>>(PENDING).unwrap_or_default();
        let requests = all.iter().map(|pending| pending.id.clone());
        let requests = requests.collect::<Vec<_>>();
        let (assertion, request) = self
            .saml
            .complete(host(&headers), &answer.response, &requests)
            .await?;
        // Each login can be completed once.
        let place = all.iter().position(|pending| pending.id == request);
        let place = place.ok_or_else(|| SamlError::Invalid("it has ended".to_owned()))?;
        let pending = all.remove(place);
        session.insert(PENDING, all)?;
        let user = self
            .users
            .recognise(&assertion)
            .await
            .map_err(|error| AppError::Internal(error.to_string()))?;
        let Some(user) = user else {
            let name = assertion.name_id.unwrap_or_default();
            self.audit
                .record(AuditEvent::new("login_failed").user_name(name))
                .await;
            return Err(AppError::Forbidden);
        };
        session.login(user)?;
        Ok(Redirect::to(&pending.next))
    }
}
