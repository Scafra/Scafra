//! Redis, and servers that speak its protocol, such as Valkey.
//!
//! Add the crate to `Cargo.toml` and take [`Redis`] in a component:
//!
//! ```ignore
//! use scafra::prelude::*;
//! use scafra_redis::{redis::AsyncCommands, Redis, RedisError};
//!
//! #[service]
//! pub struct Visits {
//!     redis: Redis,
//! }
//!
//! impl Visits {
//!     pub async fn count(&self, page: &str) -> Result<u64, RedisError> {
//!         Ok(self.redis.connection().incr(page, 1).await?)
//!     }
//! }
//! ```
//!
//! | Setting | Meaning | Default |
//! |---|---|---|
//! | `redis.url` | `redis://`, or `rediss://` for TLS | a container in debug builds |
//! | `redis.connections` | connections that commands are spread over | 4 |
//! | `redis.timeout_ms` | limit for each command | 5000 |
//! | `redis.rate_limits` | `#[limits(rate = "5/1m")]` counts for all instances together | `false` |
//! | `redis.idempotency` | `#[idempotent]` keeps its answers for all instances together | `false` |
//! | `cache.store: redis` | keeps the caches of `scafra-cache`, with the feature `cache` | `local` |
//! | `cache.store: layered` | the same, with a copy in the memory of each instance | `local` |
//! | `redis.sessions` | keeps the sessions of `scafra-session`, with the feature `sessions` | `false` |
//! | `redis.channels` | messages of `scafra-channels` reach the clients of every instance, with the feature `channels` | `false` |
//!
//! `/ready` asks the server with `PING`. In `#[scafra::test]` each test has a
//! database of its own.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

#[cfg(feature = "web")]
pub mod answers;
#[cfg(feature = "cache")]
pub mod caches;
#[cfg(feature = "channels")]
pub mod channels;
#[cfg(feature = "web")]
pub mod rates;
#[cfg(feature = "sessions")]
pub mod sessions;

use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};

pub use redis;
use redis::{
    aio::{ConnectionManager, ConnectionManagerConfig},
    Client, IntoConnectionInfo,
};
use scafra::{
    extension::{Container, DevError, Extension},
    prelude::*,
};
use serde::{Deserialize, Serialize};

/// The section `redis` of the configuration.
#[derive(Debug, Clone, Serialize, Deserialize, Config)]
#[config(prefix = "redis")]
#[serde(default)]
pub struct RedisSettings {
    /// `redis://user:password@host:6379/0`, or `rediss://` for TLS.
    pub url: Option<Secret>,
    /// Commands are spread over this many connections.
    pub connections: u32,
    /// The limit for one command.
    pub timeout_ms: u64,
    /// `#[limits(rate = "5/1m")]` counts for all instances together.
    pub rate_limits: bool,
    /// `#[idempotent]` keeps its answers here, for all instances together.
    pub idempotency: bool,
    /// Keeps the sessions of `scafra-session` here.
    pub sessions: bool,
    /// Messages of `scafra-channels` reach the clients of every instance.
    pub channels: bool,
}

impl Default for RedisSettings {
    fn default() -> Self {
        Self {
            url: None,
            connections: 4,
            timeout_ms: 5_000,
            rate_limits: false,
            idempotency: false,
            sessions: false,
            channels: false,
        }
    }
}

/// The address is never part of the message, because it can have a password.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RedisError {
    /// There is no address, and Docker could not start a server.
    #[error("set `redis.url`, for example with the environment variable SCAFRA_REDIS_URL")]
    NoAddress,
    /// The address is not valid.
    #[error("`redis.url` is not valid; write `redis://host:6379`")]
    Address,
    /// The server for development did not start.
    #[error(transparent)]
    Development(#[from] DevError),
    /// Redis refused a command, or does not answer.
    #[error("Redis did not answer: {0}")]
    Command(#[from] redis::RedisError),
}

/// Connections to one server. Clones share them.
#[derive(Clone)]
pub struct Redis {
    connections: Arc<[ConnectionManager]>,
    /// Makes connections that listen.
    #[cfg(any(feature = "cache", feature = "channels"))]
    client: Client,
    next: Arc<AtomicUsize>,
}

impl std::fmt::Debug for Redis {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Redis")
            .field("connections", &self.connections.len())
            .finish()
    }
}

impl Redis {
    /// Connects to a server without an application. A connection that breaks is
    /// made again.
    pub async fn connect(settings: &RedisSettings) -> Result<Self, RedisError> {
        let url = settings.url.as_ref().ok_or(RedisError::NoAddress)?;
        Self::open(url.expose(), None, settings).await
    }

    async fn open(
        url: &str,
        database: Option<i64>,
        settings: &RedisSettings,
    ) -> Result<Self, RedisError> {
        let mut address = url
            .into_connection_info()
            .map_err(|_| RedisError::Address)?;
        if let Some(database) = database {
            let settings = address.redis_settings().clone().set_db(database);
            address = address.set_redis_settings(settings);
        }
        let client = Client::open(address).map_err(|_| RedisError::Address)?;
        let limits = ConnectionManagerConfig::new()
            .set_response_timeout(Some(Duration::from_millis(settings.timeout_ms)))
            .set_connection_timeout(Some(Duration::from_millis(settings.timeout_ms)));
        let mut connections = Vec::new();
        for _ in 0..settings.connections.max(1) {
            connections.push(
                client
                    .get_connection_manager_with_config(limits.clone())
                    .await?,
            );
        }
        Ok(Self {
            connections: connections.into(),
            #[cfg(any(feature = "cache", feature = "channels"))]
            client,
            next: Arc::default(),
        })
    }

    /// A connection for `redis::AsyncCommands`, `redis::pipe` and scripts.
    ///
    /// Others use it at the same time, so do not send commands that wait, such
    /// as `BLPOP`. Start a client of your own for them.
    pub fn connection(&self) -> ConnectionManager {
        let next = self.next.fetch_add(1, Ordering::Relaxed) % self.connections.len();
        self.connections[next].clone()
    }

    /// `true` when the server answers.
    pub async fn is_healthy(&self) -> bool {
        redis::cmd("PING")
            .query_async::<String>(&mut self.connection())
            .await
            .is_ok()
    }
}

/// Another name for each instance, which does not need its own messages.
#[cfg(any(feature = "cache", feature = "channels"))]
fn instance_name() -> String {
    use std::hash::{BuildHasher, RandomState};
    let half = || RandomState::new().hash_one(std::process::id());
    format!("{:016x}{:016x}", half(), half())
}

impl AsyncResource for Redis {
    type ShutdownError = std::convert::Infallible;

    /// The connections close with the last clone.
    async fn shutdown(
        &self,
        _reason: ShutdownReason,
        _policy: ShutdownPolicy,
    ) -> Result<(), Self::ShutdownError> {
        Ok(())
    }
}

#[cfg(feature = "web")]
impl From<RedisError> for scafra::AppError {
    /// The log has the reason. The client reads that something went wrong.
    fn from(error: RedisError) -> Self {
        Self::internal(error)
    }
}

/// Databases in the container, so that tests do not see each other.
const TEST_DATABASES: i64 = 10_000;

fn container() -> Container {
    Container::new("redis", "valkey/valkey:8-alpine", 6379)
        .arguments(["valkey-server", "--save", "", "--databases"])
        .arguments([TEST_DATABASES.to_string()])
        .ready_when(["valkey-cli", "ping"])
}

/// Used unless the application provides its own.
#[provides(default)]
pub async fn redis_client(
    settings: Settings<RedisSettings>,
    extension: Extension,
) -> Result<Redis, RedisError> {
    let redis = open_for(&settings, &extension).await?;
    let checked = redis.clone();
    extension.health_check("redis", move || {
        let redis = checked.clone();
        async move { redis.is_healthy().await }
    });
    Ok(redis)
}

/// The configured server, or a container for development and tests.
async fn open_for(settings: &RedisSettings, extension: &Extension) -> Result<Redis, RedisError> {
    match &settings.url {
        Some(url) => Redis::open(url.expose(), None, settings).await,
        None => {
            let service = extension
                .dev_service(container)
                .await?
                .ok_or(RedisError::NoAddress)?;
            let url = format!("redis://127.0.0.1:{}", service.port());
            let database = if extension.is_test() {
                Some(test_database(&url).await?)
            } else {
                None
            };
            Redis::open(&url, database, settings).await
        }
    }
}

/// Finds a database that no other test uses now, and empties it.
async fn test_database(url: &str) -> Result<i64, RedisError> {
    let client = Client::open(url)?;
    let mut connection = client.get_multiplexed_async_connection().await?;
    let number: i64 = redis::cmd("INCR")
        .arg("scafra:tests")
        .query_async(&mut connection)
        .await?;
    // The first one has the counter.
    let database = 1 + number % (TEST_DATABASES - 1);
    redis::pipe()
        .cmd("SELECT")
        .arg(database)
        .cmd("FLUSHDB")
        .query_async::<()>(&mut connection)
        .await?;
    Ok(database)
}

scafra::module!();
