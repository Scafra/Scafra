//! The page at `/login/ldap`.

use std::fmt::Write as _;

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
use scafra_session::{is_own_page, Session};
use serde::Deserialize;

use crate::Ldap;

/// What the page can be told.
#[derive(Debug, Deserialize)]
pub struct Begin {
    next: Option<String>,
}

/// What a person writes.
#[derive(Deserialize)]
pub struct Login {
    name: String,
    password: Secret,
    next: Option<String>,
}

/// The page that asks for the name and the password.
#[controller("/login/ldap", public)]
pub struct LdapRoutes {
    ldap: Ldap,
}

#[routes]
impl LdapRoutes {
    #[get("/")]
    async fn ask(&self, Query(begin): Query<Begin>) -> Result<Response> {
        if !self.ldap.has_page() {
            return Err(AppError::NotFound);
        }
        Ok(page(StatusCode::OK, begin.next.as_deref(), "", None))
    }

    #[post("/")]
    #[limits(rate = "10/1m")]
    async fn check(&self, session: Session, Form(login): Form<Login>) -> Result<Response> {
        if !self.ldap.has_page() {
            return Err(AppError::NotFound);
        }
        let name = login.name.trim();
        let next = login.next.as_deref();
        let Some(user) = self.ldap.login(name, login.password.expose()).await? else {
            let problem = "The name or the password is not right.";
            return Ok(page(StatusCode::UNAUTHORIZED, next, name, Some(problem)));
        };
        session.login(user)?;
        let next = next.filter(|next| is_own_page(next));
        let next = next.unwrap_or_else(|| self.ldap.after_login());
        Ok(Redirect::to(next).into_response())
    }
}

fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        if matches!(character, '<' | '>' | '&' | '"' | '\'') {
            let _ = write!(escaped, "&#{};", u32::from(character));
        } else {
            escaped.push(character);
        }
    }
    escaped
}

fn page(status: StatusCode, next: Option<&str>, name: &str, problem: Option<&str>) -> Response {
    let next = next.filter(|next| is_own_page(next)).unwrap_or_default();
    let problem = problem.map_or_else(String::new, |problem| {
        format!("<p role=\"alert\">{}</p>", escape(problem))
    });
    let page = format!(
        include_str!("page.html"),
        next = escape(next),
        name = escape(name),
        problem = problem,
    );
    let mut response = written(status, "text/html; charset=utf-8", page);
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'none'; style-src 'unsafe-inline'; form-action 'self'; \
             frame-ancestors 'none'; base-uri 'none'",
        ),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_written_is_not_html() {
        assert_eq!(escape("<b a=\"'&"), "&#60;b a=&#34;&#39;&#38;");
    }
}
