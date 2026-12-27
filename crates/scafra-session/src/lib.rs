//! Logins in a cookie.
//!
//! The browser has a random secret, and the server has everything else. The
//! store only has a fingerprint of the secret, so that nobody who reads it can
//! take over a session.
//!
//! Requests that change something must come from a page of the application when
//! they have the cookie. See [`origin`].

//!
//! # Use
//!
//! ```yaml
//! security:
//!   enabled: true
//!   session:
//!     enabled: true
//!     login_path: /login
//! ```
//!
//! Then take [`Session`] in the route that checks the login. Every other route
//! asks for [`CurrentUser`], `#[roles]` or `#[scopes]` as
//! with a token.
//!
//! With the feature `database`, sessions are in the table `scafra_sessions` of
//! the main database. `scafra-redis` keeps them with `redis.sessions: true`, and
//! a provider of `Arc<dyn SessionStore>` in the application anywhere else.
//! Otherwise they are in memory, which production does not start with.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod middleware;
pub mod origin;
pub mod session;
pub mod store;

pub use middleware::{layer, SessionLogin};
pub use session::{Session, SessionError};
#[cfg(feature = "database")]
pub use store::{DatabaseSessions, TABLE};
pub use store::{MemorySessions, SavedSession, SessionStore, StoreError};

use std::sync::atomic::{AtomicI64, Ordering};

use scafra::{extension::Extension, prelude::*};
use scafra_security::SessionConfig;

/// The sessions of every user. Inject it to end them:
///
/// ```ignore
/// users.set_password(user.id, &hash).await?;
/// sessions.end_all(&user.email).await?;
/// ```
#[derive(Clone)]
pub struct Sessions(Arc<State>);

struct State {
    config: SessionConfig,
    store: Arc<dyn SessionStore>,
    clock: Clock,
    tidied: AtomicI64,
}

/// How often sessions that have run out are removed.
const TIDY: i64 = 10 * 60 * 1000;

impl std::fmt::Debug for Sessions {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Sessions")
            .field("config", &self.0.config)
            .finish_non_exhaustive()
    }
}

impl Sessions {
    /// Sessions that are kept in this store.
    pub fn new(config: &SessionConfig, store: Arc<dyn SessionStore>, clock: Clock) -> Self {
        Self(Arc::new(State {
            config: config.clone(),
            store,
            tidied: AtomicI64::new(clock.unix_millis()),
            clock,
        }))
    }

    /// Ends every session of a user, on all devices. Answers with how many
    /// there were. Call it when a password is changed or access is taken away.
    pub async fn end_all(&self, user: &str) -> Result<u64, SessionError> {
        let ended = self.0.store.delete_user(user, None).await;
        ended.map_err(SessionError::Store)
    }

    /// As [`Sessions::end_all`], but the user stays signed in here.
    pub async fn end_others(&self, session: &Session) -> Result<u64, SessionError> {
        let user = session.user();
        let Some(user) = user.as_ref().and_then(CurrentUser::name) else {
            return Ok(0);
        };
        let ended = self.0.store.delete_user(user, session.key()).await;
        ended.map_err(SessionError::Store)
    }

    pub(crate) fn config(&self) -> &SessionConfig {
        &self.0.config
    }

    pub(crate) fn store(&self) -> &dyn SessionStore {
        &*self.0.store
    }

    pub(crate) fn now(&self) -> i64 {
        self.0.clock.unix_millis()
    }

    pub(crate) async fn tidy(&self) {
        let now = self.now();
        let last = self.0.tidied.load(Ordering::Relaxed);
        let is_mine = now.saturating_sub(last) >= TIDY
            && self
                .0
                .tidied
                .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok();
        if is_mine {
            if let Err(error) = self.0.store.delete_expired(now).await {
                tracing::warn!(%error, "old sessions could not be removed");
            }
        }
    }
}

/// Keeps sessions in the database, unless the application provides another
/// store.
#[cfg(feature = "database")]
#[provides(default)]
/// Chooses where sessions are kept: the database, Redis or the memory.
pub fn session_store(database: Db) -> Arc<dyn SessionStore> {
    Arc::new(DatabaseSessions::new(database))
}

#[cfg(not(feature = "database"))]
#[provides(default)]
/// Chooses where sessions are kept: the database, Redis or the memory.
pub fn session_store(extension: Extension) -> Result<Arc<dyn SessionStore>, NoStore> {
    if extension.is_production() {
        return Err(NoStore);
    }
    Ok(Arc::new(MemorySessions::default()))
}

/// Where an identity provider lets the browser send its answer, for SAML.
///
/// This is the one address that may get a form from another site although the
/// browser has a session. The request is handled without the session, and
/// whatever the route does counts for a new one.
pub const SAML_CALLBACK: &str = "/login/saml/callback";

/// Whether an address from a request, such as `next` after a login, is a page of
/// this application. A link could otherwise send a person who signs in to
/// another site. `//other.example` is one too, and browsers read `\` as `/`.
pub fn is_own_page(address: &str) -> bool {
    address.starts_with('/')
        && !address.starts_with("//")
        && !address.contains('\\')
        && !address.contains(|character: char| character.is_control())
}

/// Sessions in memory end with the instance, and the others do not have them.
#[cfg(not(feature = "database"))]
#[derive(Debug, thiserror::Error)]
#[error("select the feature `database` of `scafra-session`, or set `redis.sessions: true`, so that every instance has the sessions")]
pub struct NoStore;

/// Puts sessions around every route.
#[provides(keep, when = "security.session.enabled")]
pub async fn sessions(
    store: Arc<dyn SessionStore>,
    clock: Clock,
    extension: Extension,
) -> Result<Sessions, SessionError> {
    let ready = store.prepare(&extension).await;
    ready.map_err(SessionError::Store)?;
    let config = extension
        .config()
        .map_err(|error| SessionError::Store(error.into()))?;
    let config = &config.security.session;
    let sessions = Sessions::new(config, store, clock);
    let around = sessions.clone();
    extension.around_routes(move |router| layer(router, around.clone()));
    extension.authenticate_with(SessionLogin);
    Ok(sessions)
}

impl AsyncResource for Sessions {
    type ShutdownError = std::convert::Infallible;

    async fn shutdown(
        &self,
        _reason: ShutdownReason,
        _policy: ShutdownPolicy,
    ) -> Result<(), Self::ShutdownError> {
        Ok(())
    }
}

scafra::module!();
