use std::{future::Future, pin::Pin, time::Duration};

use serde::{Deserialize, Serialize};

/// What went wrong in a store.
pub type StoreError = Box<dyn std::error::Error + Send + Sync>;

/// What another instance did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Change {
    /// One value was removed or replaced.
    Value {
        /// The name of the cache.
        cache: String,
        /// The key, as the store knows it.
        key: String,
    },
    /// Every value of one cache was removed.
    Cache {
        /// The name of the cache.
        cache: String,
    },
    /// Messages were missed, so nothing in memory can be trusted.
    Unknown,
}

impl Change {
    /// One value was removed or replaced.
    pub fn value(cache: &str, key: &str) -> Self {
        Self::Value {
            cache: cache.to_owned(),
            key: key.to_owned(),
        }
    }
}

/// Called for each [`Change`] that another instance makes.
pub type Follower = Box<dyn Fn(Change) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;

/// A store that all instances share. `scafra-redis` has one.
#[async_trait::async_trait]
pub trait RemoteStore: Send + Sync {
    /// The value, or `None` when it is not there or too old.
    async fn get(&self, cache: &str, key: &str) -> Result<Option<Vec<u8>>, StoreError>;

    /// Keeps a value for some time.
    async fn put(
        &self,
        cache: &str,
        key: &str,
        value: Vec<u8>,
        ttl: Duration,
    ) -> Result<(), StoreError>;

    /// Forgets one value.
    async fn remove(&self, cache: &str, key: &str) -> Result<(), StoreError>;

    /// Removes every value of one cache.
    async fn clear(&self, cache: &str) -> Result<(), StoreError>;

    /// Tells every other instance about a change. Only `cache.store: layered`
    /// needs it.
    async fn announce(&self, _change: &Change) -> Result<(), StoreError> {
        Ok(())
    }

    /// Calls `follower` for the changes of the others from now on, and with
    /// [`Change::Unknown`] when some of them can have been missed.
    fn follow(&self, _follower: Follower) {}
}
