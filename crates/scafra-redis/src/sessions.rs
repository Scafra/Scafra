//! Sessions of `scafra-session` that every instance finds in Redis.

use redis::AsyncCommands;
use scafra::{extension::Extension, prelude::*};
use scafra_session::{SavedSession, SessionStore, StoreError};

use crate::Redis;

/// Keeps sessions until they run out. The application uses it when
/// `redis.sessions` is `true`.
#[derive(Debug, Clone)]
pub struct RedisSessions {
    redis: Redis,
    prefix: String,
}

impl RedisSessions {
    /// `prefix` keeps applications that share a server apart.
    pub fn new(redis: Redis, prefix: impl Into<String>) -> Self {
        Self {
            redis,
            prefix: prefix.into(),
        }
    }

    fn session(&self, key: &str) -> String {
        format!("{}:session:{key}", self.prefix)
    }

    /// The keys of the sessions of one user.
    fn sessions_of(&self, user: &str) -> String {
        format!("{}:sessions-of:{user}", self.prefix)
    }

    /// `false` when `only_if_there` and it is not.
    async fn save(
        &self,
        key: &str,
        session: SavedSession,
        now: i64,
        only_if_there: bool,
    ) -> Result<bool, StoreError> {
        let mut redis = self.redis.connection();
        let left = session.expires.saturating_sub(now).max(1);
        let mut set = redis::cmd("SET");
        set.arg(self.session(key))
            .arg(&session.data)
            .arg("PX")
            .arg(left);
        if only_if_there {
            set.arg("XX");
        }
        let saved: Option<String> = set.query_async(&mut redis).await?;
        if saved.is_none() {
            return Ok(false);
        }
        if let Some(user) = &session.user {
            let list = self.sessions_of(user);
            // The list must live as long as the last session in it.
            redis::pipe()
                .sadd(&list, key)
                .ignore()
                .cmd("PEXPIRE")
                .arg(&list)
                .arg(left)
                .arg("NX")
                .ignore()
                .cmd("PEXPIRE")
                .arg(&list)
                .arg(left)
                .arg("GT")
                .ignore()
                .query_async::<()>(&mut redis)
                .await?;
        }
        Ok(true)
    }
}

#[async_trait::async_trait]
impl SessionStore for RedisSessions {
    async fn load(&self, key: &str, _now: i64) -> Result<Option<String>, StoreError> {
        Ok(self.redis.connection().get(self.session(key)).await?)
    }

    async fn create(&self, key: &str, session: SavedSession, now: i64) -> Result<(), StoreError> {
        self.save(key, session, now, false).await?;
        Ok(())
    }

    async fn update(&self, key: &str, session: SavedSession, now: i64) -> Result<bool, StoreError> {
        self.save(key, session, now, true).await
    }

    async fn delete(&self, key: &str) -> Result<(), StoreError> {
        self.redis
            .connection()
            .del::<_, ()>(self.session(key))
            .await?;
        Ok(())
    }

    async fn delete_user(&self, user: &str, keep: Option<&str>) -> Result<u64, StoreError> {
        let mut redis = self.redis.connection();
        let list = self.sessions_of(user);
        let keys: Vec<String> = redis.smembers(&list).await?;
        let mut ended = 0;
        for key in keys.iter().filter(|key| Some(key.as_str()) != keep) {
            ended += redis.del::<_, u64>(self.session(key)).await?;
            redis.srem::<_, _, ()>(&list, key).await?;
        }
        Ok(ended)
    }

    /// Redis does it.
    async fn delete_expired(&self, _now: i64) -> Result<u64, StoreError> {
        Ok(0)
    }
}

/// Keeps sessions in Redis when `redis.sessions` is true.
#[provides(when = "redis.sessions")]
pub fn redis_sessions(redis: Redis, extension: Extension) -> Arc<dyn SessionStore> {
    Arc::new(RedisSessions::new(redis, extension.application()))
}
