use std::collections::BTreeMap;

use scafra::prelude::*;
use serde::{Deserialize, Serialize};

/// Where the values are.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum StoreKind {
    /// In the memory of this process.
    #[default]
    Local,
    /// Shared by all instances.
    Redis,
    /// Shared by all instances, and what this process used lately is in its own
    /// memory too. The others hear when a value is removed.
    Layered,
}

/// The section `cache` of the configuration.
#[derive(Debug, Clone, Serialize, Deserialize, Config)]
#[config(prefix = "cache")]
#[serde(default)]
pub struct CacheSettings {
    /// Whether anything is kept. Without it every call does the work.
    pub enabled: bool,
    /// Where values are kept.
    pub store: StoreKind,
    /// How long a value is used.
    pub ttl_seconds: u64,
    /// With `layered`, how long a value is used without asking Redis. An
    /// instance that misses a message has an old value for no longer than this.
    pub local_ttl_seconds: u64,
    /// The largest number of values in the memory of this process.
    pub max_entries: u64,
    /// What is different for one cache.
    pub caches: BTreeMap<String, OneCache>,
}

/// The settings of one cache. What is missing is the same as for all.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OneCache {
    /// Whether this cache keeps anything.
    pub enabled: Option<bool>,
    /// Where this cache keeps its values.
    pub store: Option<StoreKind>,
    /// How long a value is kept.
    pub ttl_seconds: Option<u64>,
    /// With `layered`, how long a value is used without asking Redis.
    pub local_ttl_seconds: Option<u64>,
    /// How many values are kept in memory.
    pub max_entries: Option<u64>,
}

impl Default for CacheSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            store: StoreKind::Local,
            ttl_seconds: 300,
            local_ttl_seconds: 30,
            max_entries: 10_000,
            caches: BTreeMap::new(),
        }
    }
}

impl CacheSettings {
    /// Whether some cache keeps its values there.
    pub fn uses(&self, store: StoreKind) -> bool {
        self.store == store || self.caches.values().any(|cache| cache.store == Some(store))
    }
}
