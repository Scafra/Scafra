//! Where sessions are kept.

use std::{
    collections::HashMap,
    sync::{Mutex, PoisonError},
};

use scafra::extension::Extension;

/// What went wrong in a store.
pub type StoreError = Box<dyn std::error::Error + Send + Sync>;

/// A session as a store sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedSession {
    /// JSON.
    pub data: String,
    /// Who is signed in.
    pub user: Option<String>,
    /// Milliseconds since 1970.
    pub expires: i64,
}

/// Where the sessions of all instances are kept.
///
/// The database of the application is used, unless there is another provider
/// of `Arc<dyn SessionStore>`. `scafra-redis` has one: set
/// `redis.sessions: true`.
#[async_trait::async_trait]
pub trait SessionStore: Send + Sync {
    /// Runs once before the application starts.
    async fn prepare(&self, _extension: &Extension) -> Result<(), StoreError> {
        Ok(())
    }

    /// `None` when the session is not there, or has run out at `now`.
    async fn load(&self, key: &str, now: i64) -> Result<Option<String>, StoreError>;

    /// Saves a new session.
    async fn create(&self, key: &str, session: SavedSession, now: i64) -> Result<(), StoreError>;

    /// `false` when the session is gone. It must not be made again, because it
    /// was ended by another request.
    async fn update(&self, key: &str, session: SavedSession, now: i64) -> Result<bool, StoreError>;

    /// Ends a session.
    async fn delete(&self, key: &str) -> Result<(), StoreError>;

    /// Ends the sessions of a user, except the one with the key `keep`.
    async fn delete_user(&self, user: &str, keep: Option<&str>) -> Result<u64, StoreError>;

    /// Called now and then.
    async fn delete_expired(&self, now: i64) -> Result<u64, StoreError>;
}

/// Sessions in the memory of one instance. They are gone when it stops, so this
/// is for tests and small tools.
#[derive(Debug, Default)]
pub struct MemorySessions(Mutex<HashMap<String, SavedSession>>);

impl MemorySessions {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, SavedSession>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn remove(&self, gone: impl Fn(&str, &SavedSession) -> bool) -> u64 {
        let mut sessions = self.lock();
        let before = sessions.len();
        sessions.retain(|key, session| !gone(key, session));
        (before - sessions.len()) as u64
    }
}

#[async_trait::async_trait]
impl SessionStore for MemorySessions {
    async fn load(&self, key: &str, now: i64) -> Result<Option<String>, StoreError> {
        let sessions = self.lock();
        let session = sessions.get(key).filter(|session| session.expires > now);
        Ok(session.map(|session| session.data.clone()))
    }

    async fn create(&self, key: &str, session: SavedSession, _now: i64) -> Result<(), StoreError> {
        self.lock().insert(key.to_owned(), session);
        Ok(())
    }

    async fn update(
        &self,
        key: &str,
        session: SavedSession,
        _now: i64,
    ) -> Result<bool, StoreError> {
        Ok(match self.lock().get_mut(key) {
            Some(saved) => {
                *saved = session;
                true
            }
            None => false,
        })
    }

    async fn delete(&self, key: &str) -> Result<(), StoreError> {
        self.lock().remove(key);
        Ok(())
    }

    async fn delete_user(&self, user: &str, keep: Option<&str>) -> Result<u64, StoreError> {
        Ok(self.remove(|key, session| session.user.as_deref() == Some(user) && Some(key) != keep))
    }

    async fn delete_expired(&self, now: i64) -> Result<u64, StoreError> {
        Ok(self.remove(|_, session| session.expires <= now))
    }
}

#[cfg(feature = "database")]
pub use data::{DatabaseSessions, TABLE};

#[cfg(feature = "database")]
mod data {
    use scafra::{data::Driver, Db};

    use super::{Extension, SavedSession, SessionStore, StoreError};

    /// The statements that make the table, for every database.
    pub const TABLE: &str = "create table if not exists scafra_sessions (
    id varchar(64) not null primary key,
    user_name varchar(200),
    expires bigint not null,
    data text not null
);
create index scafra_sessions_user on scafra_sessions (user_name);
create index scafra_sessions_expires on scafra_sessions (expires)";

    /// Uses the table `scafra_sessions`.
    pub struct DatabaseSessions<D: Driver>(Db<D>);

    impl<D: Driver> DatabaseSessions<D> {
        /// Keeps sessions in the table `scafra_sessions`.
        pub fn new(database: Db<D>) -> Self {
            Self(database)
        }
    }

    #[async_trait::async_trait]
    impl<D: Driver> SessionStore for DatabaseSessions<D> {
        async fn prepare(&self, extension: &Extension) -> Result<(), StoreError> {
            extension.table(&self.0, "scafra_sessions", TABLE).await?;
            Ok(())
        }

        async fn load(&self, key: &str, now: i64) -> Result<Option<String>, StoreError> {
            let row = self
                .0
                .statement("select data from scafra_sessions where id = ? and expires > ?")
                .bind(key)
                .bind(now)
                .fetch_optional()
                .await?;
            Ok(row.map(|row| row.text("data")).transpose()?)
        }

        async fn create(
            &self,
            key: &str,
            session: SavedSession,
            _now: i64,
        ) -> Result<(), StoreError> {
            self.0
                .statement(
                    "insert into scafra_sessions (id, user_name, expires, data) \
                     values (?, ?, ?, ?)",
                )
                .bind(key)
                .bind(session.user)
                .bind(session.expires)
                .bind(session.data)
                .execute()
                .await?;
            Ok(())
        }

        async fn update(
            &self,
            key: &str,
            session: SavedSession,
            _now: i64,
        ) -> Result<bool, StoreError> {
            let changed = self
                .0
                .statement(
                    "update scafra_sessions set user_name = ?, expires = ?, data = ? where id = ?",
                )
                .bind(session.user)
                .bind(session.expires)
                .bind(session.data)
                .bind(key)
                .execute()
                .await?;
            Ok(changed == 1)
        }

        async fn delete(&self, key: &str) -> Result<(), StoreError> {
            self.0
                .statement("delete from scafra_sessions where id = ?")
                .bind(key)
                .execute()
                .await?;
            Ok(())
        }

        async fn delete_user(&self, user: &str, keep: Option<&str>) -> Result<u64, StoreError> {
            Ok(self
                .0
                .statement("delete from scafra_sessions where user_name = ? and id <> ?")
                .bind(user)
                .bind(keep.unwrap_or_default())
                .execute()
                .await?)
        }

        async fn delete_expired(&self, now: i64) -> Result<u64, StoreError> {
            Ok(self
                .0
                .statement("delete from scafra_sessions where expires <= ?")
                .bind(now)
                .execute()
                .await?)
        }
    }
}
