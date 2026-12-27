//! What the browser visits.

use scafra::{
    prelude::*,
    web::axum::{http::header, response::Redirect},
};
use scafra_session::Session;
use serde::Deserialize;

use crate::{
    provider::{Oidc, OidcError, Pending},
    OidcUsers,
};

/// Logins that have begun, such as in several tabs.
const PENDING: &str = "oidc.pending";
/// Shown to the provider when the user leaves.
const TOKEN: &str = "oidc.token";
const MOST_PENDING: usize = 5;

/// What `/login/oidc` can be told.
#[derive(Debug, Deserialize)]
pub struct Begin {
    next: Option<String>,
}

/// What the provider sends back.
#[derive(Debug, Deserialize)]
pub struct Callback {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

fn host(headers: &HeaderMap) -> Option<&str> {
    headers.get(header::HOST)?.to_str().ok()
}

fn own_page(next: Option<String>) -> Option<String> {
    next.filter(|next| scafra_session::is_own_page(next))
}

/// The three addresses of a login somewhere else.
#[controller("/", public)]
pub struct OidcRoutes {
    oidc: Arc<Oidc>,
    users: Arc<dyn OidcUsers>,
    audit: Audit,
}

#[routes]
impl OidcRoutes {
    #[get("/login/oidc")]
    async fn begin(
        &self,
        session: Session,
        headers: HeaderMap,
        Query(begin): Query<Begin>,
    ) -> Result<Redirect> {
        let next = own_page(begin.next).unwrap_or_else(|| self.oidc.settings().after_login.clone());
        let (address, pending) = self.oidc.begin(host(&headers), next).await?;
        let mut all = session.get::<Vec<Pending>>(PENDING).unwrap_or_default();
        if all.len() >= MOST_PENDING {
            all.remove(0);
        }
        all.push(pending);
        session.insert(PENDING, all)?;
        Ok(Redirect::to(&address))
    }

    #[get("/login/oidc/callback")]
    async fn complete(
        &self,
        session: Session,
        headers: HeaderMap,
        Query(callback): Query<Callback>,
    ) -> Result<Redirect> {
        let invalid = |reason: &str| OidcError::Invalid(reason.to_owned());
        // Each login can be completed once.
        let all = session.take::<Vec<Pending>>(PENDING).unwrap_or_default();
        let state = callback.state.ok_or_else(|| invalid("there is no state"))?;
        let (mine, others): (Vec<_>, Vec<_>) =
            all.into_iter().partition(|pending| pending.state == state);
        if !others.is_empty() {
            session.insert(PENDING, others)?;
        }
        let pending = mine
            .into_iter()
            .next()
            .ok_or_else(|| invalid("the state does not belong to this browser"))?;
        if let Some(error) = callback.error {
            // Such as when the user pressed cancel.
            return Err(OidcError::Invalid(error).into());
        }
        let code = callback.code.ok_or_else(|| invalid("there is no code"))?;
        let (claims, token) = self.oidc.complete(host(&headers), code, &pending).await?;
        let user = self
            .users
            .recognise(&claims)
            .await
            .map_err(|error| AppError::Internal(error.to_string()))?;
        let Some(user) = user else {
            let name = claims.text("sub").unwrap_or_default();
            self.audit
                .record(AuditEvent::new("login_failed").user_name(name))
                .await;
            return Err(AppError::Forbidden);
        };
        session.insert(TOKEN, token)?;
        session.login(user)?;
        Ok(Redirect::to(&pending.next))
    }

    #[post("/logout/oidc")]
    async fn end(&self, session: Session, headers: HeaderMap) -> Redirect {
        let token = session.take::<String>(TOKEN);
        session.logout();
        let address = match token {
            Some(token) => self.oidc.end(host(&headers), Some(token)).await,
            None => None,
        };
        Redirect::to(
            address
                .as_deref()
                .unwrap_or(&self.oidc.settings().after_logout),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_login_only_leads_to_pages_of_the_application() {
        let page = |next: &str| own_page(Some(next.to_owned()));
        assert_eq!(page("/orders?id=1").as_deref(), Some("/orders?id=1"));
        for other in [
            "https://evil.example",
            "//evil.example",
            "/\\evil.example",
            "",
            "/a\r\nb",
        ] {
            assert_eq!(page(other), None, "{other}");
        }
    }
}
