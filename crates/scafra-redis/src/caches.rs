//! Caches of `scafra-cache` that every instance shares.

use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use futures_util::StreamExt;
use redis::AsyncCommands;
use scafra::{extension::Extension, prelude::*};
use scafra_cache::{CacheSettings, Change, Follower, RemoteStore, StoreError, StoreKind};
use serde::{Deserialize, Serialize};
use tokio::{sync::OnceCell, task::AbortHandle};

use crate::{Redis, RedisSettings};

/// Used when `cache.store` is `redis` or `layered`, for all caches or for one
/// of them.
///
/// The connection is made when a cache first needs it, so an application starts
/// without Redis too.
pub struct RedisCaches {
    connection: Arc<Connection>,
    prefix: String,
    /// Where the instances tell each other what they have removed.
    topic: String,
    /// This instance.
    name: String,
    listener: Mutex<Option<AbortHandle>>,
}

struct Connection {
    redis: OnceCell<Redis>,
    connect: Connect,
}

type Connected = Pin<Box<dyn Future<Output = Result<Redis, StoreError>> + Send>>;
type Connect = Box<dyn Fn() -> Connected + Send + Sync>;

#[derive(Serialize, Deserialize)]
struct Announcement {
    from: String,
    change: Change,
}

impl Connection {
    async fn redis(&self) -> Result<&Redis, StoreError> {
        self.redis.get_or_try_init(|| (self.connect)()).await
    }
}

impl RedisCaches {
    /// `prefix` keeps applications that share a server apart.
    pub fn new(redis: Redis, prefix: impl Into<String>) -> Self {
        let prefix = prefix.into();
        let topic = format!("{prefix}:caches");
        Self::when_needed(prefix, topic, move || {
            let redis = redis.clone();
            Box::pin(async move { Ok(redis) })
        })
    }

    fn when_needed(
        prefix: String,
        topic: String,
        connect: impl Fn() -> Connected + Send + Sync + 'static,
    ) -> Self {
        Self {
            connection: Arc::new(Connection {
                redis: OnceCell::new(),
                connect: Box::new(connect),
            }),
            prefix,
            topic,
            name: crate::instance_name(),
            listener: Mutex::default(),
        }
    }

    async fn connection(&self) -> Result<redis::aio::ConnectionManager, StoreError> {
        Ok(self.connection.redis().await?.connection())
    }

    fn name(&self, cache: &str, key: &str) -> String {
        format!("{}:cache:{cache}:{key}", self.prefix)
    }
}

impl Drop for RedisCaches {
    fn drop(&mut self) {
        let listener = self
            .listener
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(listener) = listener.take() {
            listener.abort();
        }
    }
}

/// Listens until the caches are gone, and connects again when the server does
/// not answer.
async fn listen(connection: Arc<Connection>, topic: String, own: String, follower: Follower) {
    let mut wait = SHORTEST_WAIT;
    loop {
        match listen_once(&connection, &topic, &own, &follower).await {
            // The connection has worked, so the next one probably does.
            Ok(()) => wait = SHORTEST_WAIT,
            Err(error) => {
                tracing::warn!(%error, "what other instances remove from a cache is missed");
            }
        }
        // Until it listens again, values are old for `local_ttl_seconds` at most.
        follower(Change::Unknown).await;
        tokio::time::sleep(wait).await;
        wait = (wait * 2).min(Duration::from_secs(10));
    }
}

const SHORTEST_WAIT: Duration = Duration::from_millis(100);

async fn listen_once(
    connection: &Connection,
    topic: &str,
    own: &str,
    follower: &Follower,
) -> Result<(), StoreError> {
    let redis = connection.redis().await?;
    let mut messages = redis.client.get_async_pubsub().await?;
    messages.subscribe(topic).await?;
    // What happened before this moment was not heard.
    follower(Change::Unknown).await;
    let mut messages = messages.into_on_message();
    while let Some(message) = messages.next().await {
        match serde_json::from_slice::<Announcement>(message.get_payload_bytes()) {
            Ok(announcement) if announcement.from == own => {}
            Ok(announcement) => follower(announcement.change).await,
            // Another version of the application says something new.
            Err(_) => follower(Change::Unknown).await,
        }
    }
    Ok(())
}

/// A cache that is slow is worse than none.
async fn in_time<T>(work: impl Future<Output = redis::RedisResult<T>>) -> Result<T, StoreError> {
    Ok(tokio::time::timeout(LONGEST, work).await??)
}

const LONGEST: Duration = Duration::from_secs(1);

/// The signs that have a meaning in a pattern of Redis.
fn as_written(text: &str) -> String {
    let mut pattern = String::new();
    for letter in text.chars() {
        if matches!(letter, '*' | '?' | '[' | ']' | '\\') {
            pattern.push('\\');
        }
        pattern.push(letter);
    }
    pattern
}

#[async_trait::async_trait]
impl RemoteStore for RedisCaches {
    async fn get(&self, cache: &str, key: &str) -> Result<Option<Vec<u8>>, StoreError> {
        let mut redis = self.connection().await?;
        in_time(redis.get(self.name(cache, key))).await
    }

    async fn put(
        &self,
        cache: &str,
        key: &str,
        value: Vec<u8>,
        ttl: Duration,
    ) -> Result<(), StoreError> {
        let mut redis = self.connection().await?;
        let ttl = ttl.as_secs().max(1);
        in_time(redis.set_ex(self.name(cache, key), value, ttl)).await
    }

    async fn remove(&self, cache: &str, key: &str) -> Result<(), StoreError> {
        let mut redis = self.connection().await?;
        in_time(redis.del(self.name(cache, key))).await
    }

    async fn clear(&self, cache: &str) -> Result<(), StoreError> {
        let mut redis = self.connection().await?;
        let pattern = format!("{}*", as_written(&self.name(cache, "")));
        let mut cursor = 0_u64;
        loop {
            let (next, keys): (u64, Vec<String>) = redis::cmd("SCAN")
                .arg(cursor)
                .arg("MATCH")
                .arg(&pattern)
                .arg("COUNT")
                .arg(500)
                .query_async(&mut redis)
                .await?;
            if !keys.is_empty() {
                redis.unlink::<_, ()>(keys).await?;
            }
            if next == 0 {
                return Ok(());
            }
            cursor = next;
        }
    }

    async fn announce(&self, change: &Change) -> Result<(), StoreError> {
        let announcement = serde_json::to_vec(&Announcement {
            from: self.name.clone(),
            change: change.clone(),
        })?;
        let mut redis = self.connection().await?;
        in_time(redis.publish(&self.topic, announcement)).await
    }

    fn follow(&self, follower: Follower) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            tracing::error!("caches in two layers are made outside Tokio, and hear of no changes");
            return;
        };
        let work = listen(
            Arc::clone(&self.connection),
            self.topic.clone(),
            self.name.clone(),
            follower,
        );
        let mut listener = self.listener.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(before) = listener.replace(runtime.spawn(work).abort_handle()) {
            before.abort();
        }
    }
}

/// They have connections of their own, because an application that needs Redis
/// for something else does not start without it, and one with a cache does.
#[provides(default)]
pub async fn redis_caches(
    caches: Settings<CacheSettings>,
    settings: Settings<RedisSettings>,
    extension: Extension,
) -> Arc<dyn RemoteStore> {
    let prefix = extension.application();
    // Topics are the same in every database of the server, and a test has one.
    let topic = match extension.test_name() {
        Some(test) => format!("{prefix}:caches:{test}"),
        None => format!("{prefix}:caches"),
    };
    let settings = RedisSettings::clone(&settings);
    let store = Arc::new(RedisCaches::when_needed(
        prefix.to_owned(),
        topic,
        move || {
            let (settings, extension) = (settings.clone(), extension.clone());
            Box::pin(async move {
                let opened = crate::open_for(&settings, &extension);
                if settings.url.is_none() {
                    // A container for development can take a while to start.
                    return Ok(opened.await?);
                }
                Ok(tokio::time::timeout(LONGEST, opened).await??)
            })
        },
    ));
    if caches.uses(StoreKind::Redis) || caches.uses(StoreKind::Layered) {
        // Before the first request.
        if let Err(error) = store.connection().await {
            tracing::warn!(%error, "Redis does not answer, so nothing is remembered yet");
        }
    }
    store
}
