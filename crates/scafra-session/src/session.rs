//! The session of one request.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use axum::{
    extract::FromRequestParts,
    http::{request::Parts, StatusCode},
    response::{IntoResponse, Response},
};
use scafra::__private::foundation::http_error::HttpError;
use scafra_security::{tokens, AuditEvent, CurrentUser};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::Value;

use crate::{origin::Source, SavedSession, Sessions, StoreError};

/// What is kept between the requests of one browser. Use it as an argument.
///
/// ```ignore
/// #[post("/login")]
/// #[public]
/// #[limits(rate = "10/1m")]
/// async fn login(session: Session, users: Arc<Users>, form: Form<Login>) -> Result<Redirect> {
///     let user = users.recognise(&form).await?;
///     session.login(CurrentUser::new(user.email).with_roles(user.roles))?;
///     Ok(Redirect::to("/"))
/// }
///
/// #[post("/logout")]
/// async fn logout(session: Session) -> Redirect {
///     session.logout();
///     Redirect::to("/")
/// }
/// ```
///
/// It can hold values too, such as a basket. They are saved when the route is
/// done, together, and the last of two requests at once wins.
#[derive(Clone)]
pub struct Session(pub(crate) Arc<Handle>);

/// Part of every request. Nothing is read from the store until it is needed.
pub(crate) struct Handle {
    pub(crate) sessions: Sessions,
    /// The fingerprint of the secret in the cookie.
    pub(crate) key: Option<String>,
    pub(crate) source: Source,
    pub(crate) is_safe: bool,
    loaded: tokio::sync::OnceCell<()>,
    state: Mutex<State>,
}

#[derive(Default)]
pub(crate) struct State {
    pub(crate) record: Record,
    /// The store has this session.
    pub(crate) exists: bool,
    pub(crate) used: bool,
    changed: bool,
    renewed: bool,
    ended: bool,
    pub(crate) events: Vec<AuditEvent>,
}

/// What the store keeps, as JSON.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Record {
    #[serde(skip_serializing_if = "Option::is_none")]
    user: Option<User>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    values: BTreeMap<String, Value>,
    /// When the session or the login began.
    since: i64,
    seen: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct User {
    name: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    roles: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    scopes: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tenant: Option<String>,
}

/// Why a session cannot be used.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SessionError {
    /// The request came from a page of another site.
    #[error("the login did not come from a page of this application")]
    ForeignPage,
    /// The user has no name.
    #[error("a user needs a name to sign in")]
    NoName,
    /// A value cannot be saved or read.
    #[error("the session cannot hold `{key}`: {error}")]
    Value {
        /// Its name.
        key: String,
        /// What was wrong with it.
        error: serde_json::Error,
    },
    /// The store does not work.
    #[error("the session store does not work: {0}")]
    Store(#[source] StoreError),
    /// `security.session.enabled` is false.
    #[error("write `security.session.enabled: true` to use sessions")]
    Disabled,
}

impl IntoResponse for SessionError {
    fn into_response(self) -> Response {
        let error = match self {
            Self::ForeignPage => HttpError::Forbidden,
            _ => {
                tracing::error!(error = %self, "a session failed");
                HttpError::Internal
            }
        };
        let status =
            StatusCode::from_u16(error.status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        (status, axum::Extension(error.problem()), axum::Json(error)).into_response()
    }
}

impl From<SessionError> for scafra::AppError {
    fn from(error: SessionError) -> Self {
        match error {
            SessionError::ForeignPage => Self::Forbidden,
            error => Self::internal(error),
        }
    }
}

/// What has to happen when the route is done.
pub(crate) enum Outcome {
    Nothing,
    /// The browser gets a new secret.
    New(String, SavedSession),
    Update(SavedSession),
    End,
}

impl Handle {
    pub(crate) fn new(
        sessions: Sessions,
        key: Option<String>,
        source: Source,
        is_safe: bool,
    ) -> Self {
        Self {
            sessions,
            key,
            source,
            is_safe,
            loaded: tokio::sync::OnceCell::new(),
            state: Mutex::default(),
        }
    }

    pub(crate) fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) async fn load(&self) -> Result<(), StoreError> {
        self.loaded
            .get_or_try_init(|| async {
                let Some(key) = &self.key else {
                    return Ok(());
                };
                let now = self.sessions.now();
                let Some(data) = self.sessions.store().load(key, now).await? else {
                    return Ok(());
                };
                // A record from a version that is not compatible is as none.
                let Ok(record) = serde_json::from_str::<Record>(&data) else {
                    return Ok(());
                };
                // The settings can have become stricter since it was saved.
                if self.expires(&record) > now {
                    let mut state = self.state();
                    state.record = record;
                    state.exists = true;
                }
                Ok(())
            })
            .await
            .copied()
    }

    /// When the login of this request runs out. A new or renewed session is
    /// seen now; the time of one that was loaded is not moved, so that a
    /// socket ends no later than the session would without other requests.
    fn ends(&self, state: &State) -> i64 {
        let record = &state.record;
        if state.exists && !state.renewed {
            return self.expires(record);
        }
        let now = self.sessions.now();
        let since = if state.exists { record.since } else { now };
        self.expires_after(now, since)
    }

    fn expires(&self, record: &Record) -> i64 {
        self.expires_after(record.seen, record.since)
    }

    fn expires_after(&self, seen: i64, since: i64) -> i64 {
        let config = self.sessions.config();
        let after = |from: i64, seconds: u64| {
            from.saturating_add(i64::try_from(seconds.saturating_mul(1000)).unwrap_or(i64::MAX))
        };
        after(seen, config.idle_timeout_seconds).min(after(since, config.lifetime_seconds))
    }

    /// Decides what to save. Nothing is written for a request that only looked,
    /// except the time now and then.
    pub(crate) fn outcome(&self) -> Result<Outcome, StoreError> {
        let now = self.sessions.now();
        let mut state = self.state();
        if state.ended && !state.renewed {
            return Ok(Outcome::End);
        }
        let idle = self.sessions.config().idle_timeout_seconds;
        let refresh = i64::try_from(idle * 1000 / 10)
            .unwrap_or(i64::MAX)
            .min(60_000);
        let is_old = state.exists && state.used && now - state.record.seen >= refresh;
        if !state.changed && !state.renewed && !is_old {
            return Ok(Outcome::Nothing);
        }
        state.record.seen = now;
        if !state.exists {
            state.record.since = now;
        }
        let session = SavedSession {
            data: serde_json::to_string(&state.record)?,
            user: state.record.user.as_ref().map(|user| user.name.clone()),
            expires: self.expires(&state.record),
        };
        if session.data.len() > MOST {
            return Err("a session can hold 60 KB; keep more in the database".into());
        }
        if state.exists && !state.renewed {
            return Ok(Outcome::Update(session));
        }
        Ok(Outcome::New(tokens::generate()?, session))
    }
}

/// `text` in MySQL has room for 64 KB.
const MOST: usize = 60 * 1024;

impl std::fmt::Debug for Session {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Session").finish_non_exhaustive()
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Session {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Response> {
        let session = parts
            .extensions
            .get::<Self>()
            .cloned()
            .ok_or_else(|| SessionError::Disabled.into_response())?;
        session
            .0
            .load()
            .await
            .map_err(|error| SessionError::Store(error).into_response())?;
        session.0.state().used = true;
        Ok(session)
    }
}

impl Session {
    pub(crate) fn key(&self) -> Option<&str> {
        self.0.key.as_deref()
    }

    /// Who has signed in here. The login is good until the session runs out,
    /// so a web socket that it opens is closed then.
    pub fn user(&self) -> Option<CurrentUser> {
        let state = self.0.state();
        let ends = scafra::clock::from_millis(self.0.ends(&state));
        state.record.user.as_ref().map(|user| {
            let known = CurrentUser::new(&user.name)
                .with_roles(user.roles.clone())
                .with_scopes(user.scopes.clone())
                .with_expiry(ends);
            match &user.tenant {
                Some(tenant) => known.with_tenant(tenant),
                None => known,
            }
        })
    }

    /// Signs a user in. The browser gets a new cookie, so that a secret from
    /// before the login is worth nothing, and the values are kept.
    ///
    /// Fails when a page of another site sent the request.
    pub fn login(&self, user: CurrentUser) -> Result<(), SessionError> {
        if !self.0.is_safe && self.0.source == Source::Foreign {
            return Err(SessionError::ForeignPage);
        }
        let name = user.name().ok_or(SessionError::NoName)?.to_owned();
        let mut state = self.0.state();
        state.record.user = Some(User {
            name,
            roles: user.roles().map(str::to_owned).collect(),
            scopes: user.scopes().map(str::to_owned).collect(),
            tenant: user.tenant().map(str::to_owned),
        });
        state.record.since = self.0.sessions.now();
        state.renewed = true;
        state.events.push(AuditEvent::new("login").user(&user));
        Ok(())
    }

    /// Ends the session and forgets its values.
    pub fn logout(&self) {
        let user = self.user();
        let mut state = self.0.state();
        if let Some(user) = user {
            state.events.push(AuditEvent::new("logout").user(&user));
        }
        state.record = Record::default();
        state.ended = true;
        state.renewed = false;
        state.changed = false;
    }

    /// Gives the browser a new secret. Do it when a user gets more access.
    pub fn renew(&self) {
        self.0.state().renewed = true;
    }

    /// A value that was put here before. `None` too when it has another type
    /// than it was saved with, as after a new release.
    pub fn get<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        let state = self.0.state();
        let value = state.record.values.get(key)?;
        T::deserialize(value).ok()
    }

    /// Keeps a value until the session ends.
    pub fn insert(&self, key: &str, value: impl Serialize) -> Result<(), SessionError> {
        let value = serde_json::to_value(value).map_err(|error| SessionError::Value {
            key: key.to_owned(),
            error,
        })?;
        let mut state = self.0.state();
        if state.record.values.get(key) != Some(&value) {
            state.record.values.insert(key.to_owned(), value);
            state.changed = true;
        }
        Ok(())
    }

    /// Reads a value and removes it, as for a message on the next page.
    pub fn take<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        let mut state = self.0.state();
        let value = state.record.values.remove(key)?;
        state.changed = true;
        serde_json::from_value(value).ok()
    }

    /// Forgets a value.
    pub fn remove(&self, key: &str) {
        let mut state = self.0.state();
        state.changed |= state.record.values.remove(key).is_some();
    }
}
