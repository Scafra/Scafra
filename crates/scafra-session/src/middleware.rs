//! Reads the cookie before a request and writes it after.

use std::{future::Future, pin::Pin, sync::Arc};

use axum::{
    extract::Request,
    http::{header, request::Parts, Extensions, HeaderMap, HeaderValue, Method},
    middleware::Next,
    response::{IntoResponse, Response},
    Router,
};
use scafra_security::{
    record_audit_event, tokens, AuditEvent, Authenticate, AuthenticationError, CurrentUser,
    SameSite, SessionConfig,
};

use crate::{
    origin::{source, Source},
    session::{Handle, Outcome},
    Session, SessionError, Sessions,
};

/// Puts sessions around the routes. The layer that checks access must be inside
/// this one.
pub fn layer(router: Router, sessions: Sessions) -> Router {
    router.layer(axum::middleware::from_fn(
        move |request: Request, next: Next| {
            let sessions = sessions.clone();
            async move { serve(sessions, request, next).await }
        },
    ))
}

async fn serve(sessions: Sessions, mut request: Request, next: Next) -> Response {
    let config = sessions.config();
    let mut key =
        secret(request.headers(), &cookie_name(config)).map(|secret| tokens::fingerprint(&secret));
    let is_safe = matches!(
        *request.method(),
        Method::GET | Method::HEAD | Method::OPTIONS | Method::TRACE
    );
    let source = source(request.headers(), request.uri(), &config.trusted_origins);
    if source != Source::Own && request.uri().path() == crate::SAML_CALLBACK {
        key = None;
    }
    if key.is_some() && !is_safe && source != Source::Own {
        tracing::warn!(?source, "a request with a session came from another page");
        let (parts, _) = request.into_parts();
        let event = AuditEvent::new("foreign_page").request(&parts);
        record_audit_event(&parts.extensions, event).await;
        return SessionError::ForeignPage.into_response();
    }
    let session = Session(Arc::new(Handle::new(
        sessions.clone(),
        key,
        source,
        is_safe,
    )));
    request.extensions_mut().insert(session.clone());
    let (parts, body) = request.into_parts();
    let origin = AuditEvent::new("").request(&parts);
    let extensions = parts.extensions.clone();
    let response = next.run(Request::from_parts(parts, body)).await;
    match finish(&session, response).await {
        Ok(response) => {
            record(&session, &extensions, &origin).await;
            sessions.tidy().await;
            response
        }
        Err(error) => error.into_response(),
    }
}

async fn finish(session: &Session, mut response: Response) -> Result<Response, SessionError> {
    let handle = &*session.0;
    let store = handle.sessions.store();
    let config = handle.sessions.config();
    let now = handle.sessions.now();
    let outcome = handle.outcome().map_err(SessionError::Store)?;
    let old = handle.key.as_deref();
    let cookie = match outcome {
        Outcome::Nothing => None,
        Outcome::Update(saved) => {
            let Some(key) = old else {
                return Ok(response);
            };
            // Another request can have ended it. It stays that way.
            store
                .update(key, saved, now)
                .await
                .map_err(SessionError::Store)?;
            None
        }
        Outcome::New(secret, saved) => {
            let key = tokens::fingerprint(&secret);
            store
                .create(&key, saved, now)
                .await
                .map_err(SessionError::Store)?;
            if let Some(old) = old {
                store.delete(old).await.map_err(SessionError::Store)?;
            }
            Some(cookie(config, &secret, true))
        }
        Outcome::End => {
            if let Some(old) = old {
                store.delete(old).await.map_err(SessionError::Store)?;
            }
            old.is_some().then(|| cookie(config, "", false))
        }
    };
    let used = handle.state().used;
    let headers = response.headers_mut();
    if let Some(cookie) = cookie {
        if let Ok(cookie) = HeaderValue::from_str(&cookie) {
            headers.append(header::SET_COOKIE, cookie);
        }
    }
    // No proxy may give the page of one user to another.
    if used && !headers.contains_key(header::CACHE_CONTROL) {
        let private = HeaderValue::from_static("no-store");
        headers.insert(header::CACHE_CONTROL, private);
    }
    Ok(response)
}

async fn record(session: &Session, extensions: &Extensions, origin: &AuditEvent) {
    let events = std::mem::take(&mut session.0.state().events);
    for mut event in events {
        event.client.clone_from(&origin.client);
        event.request.clone_from(&origin.request);
        event.request_id.clone_from(&origin.request_id);
        record_audit_event(extensions, event).await;
    }
}

/// A cookie with this prefix can only be set by this host, over HTTPS.
fn cookie_name(config: &SessionConfig) -> String {
    let prefix = if config.secure { "__Host-" } else { "" };
    format!("{prefix}{}", config.cookie)
}

fn cookie(config: &SessionConfig, secret: &str, keep: bool) -> String {
    let mut cookie = format!("{}={secret}; Path=/; HttpOnly", cookie_name(config));
    if config.secure {
        cookie.push_str("; Secure");
    }
    cookie.push_str(match config.same_site {
        SameSite::Lax => "; SameSite=Lax",
        SameSite::Strict => "; SameSite=Strict",
    });
    if !keep {
        cookie.push_str("; Max-Age=0");
    } else if config.persistent {
        cookie.push_str(&format!("; Max-Age={}", config.lifetime_seconds));
    }
    cookie
}

/// The first cookie with the name, when it can be one of ours.
fn secret(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|cookie| cookie.trim().split_once('='))
        .find(|(given, _)| *given == name)
        .map(|(_, secret)| secret)
        .filter(|secret| {
            secret.len() == 43
                && secret
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        })
        .map(str::to_owned)
}

/// Recognises the user of a session.
#[derive(Debug, Clone, Copy, Default)]
pub struct SessionLogin;

impl Authenticate for SessionLogin {
    fn authenticate<'a>(
        &'a self,
        parts: &'a Parts,
    ) -> Pin<Box<dyn Future<Output = Result<Option<CurrentUser>, AuthenticationError>> + Send + 'a>>
    {
        Box::pin(async move {
            let Some(session) = parts.extensions.get::<Session>() else {
                return Ok(None);
            };
            session.0.load().await?;
            let user = session.user();
            if user.is_some() {
                session.0.state().used = true;
            }
            Ok(user)
        })
    }

    fn challenge(&self) -> HeaderValue {
        HeaderValue::from_static("Cookie")
    }
}
