#![forbid(unsafe_code)]
#![warn(missing_docs)]
//! Remembers the results of functions.
//!
//! ```ignore
//! #[cached("prices", key = item)]
//! pub async fn price(&self, item: ItemId, currency: Currency) -> Result<Price, DataError> { ... }
//!
//! #[cache_evict("prices", key = price.item)]
//! pub async fn change(&self, price: Price) -> Result<(), DataError> { ... }
//! ```
//!
//! Without `key` all arguments are the key. It is a value with a type, and not
//! text that you put together: two functions that use the same cache with
//! different types of keys are reported as an error.
//!
//! ```yaml
//! cache:
//!   store: redis        # `local` is the default, and `layered` is both
//!   ttl_seconds: 300
//!   caches:
//!     prices: { ttl_seconds: 60, max_entries: 5000 }
//! ```
//!
//! - Only `Ok` is remembered.
//! - Callers who ask for the same key at the same time wait for one
//!   calculation.
//! - In a transaction the function always runs, because it can see changes that
//!   are undone later. What is removed or stored there is so after the commit.
//! - When Redis does not answer, the function runs as if there was no cache.
//!   `/metrics` counts it.
//!
//! With `store: layered` a value from Redis is in the memory of the process too,
//! for `local_ttl_seconds`. An instance that removes or replaces a value tells
//! the others. When the connection to Redis breaks, a message can be missed, so
//! everything in memory is dropped.
//!
//! `scafra-redis` with the feature `cache` offers the shared store. Take
//! [`Caches`] in a component to use a cache without an attribute.

/// The caches, and what `#[cached]` uses.
pub mod caches;
mod flights;
mod local;
/// The section `cache` of the configuration.
pub mod settings;
/// What a store that several instances share must do.
pub mod store;

use scafra::{extension::Extension, prelude::*};

pub use caches::{Cache, CacheError, Caches, Key};
pub use scafra_macros::{cache_evict, cache_put, cached};
pub use settings::{CacheSettings, OneCache, StoreKind};
pub use store::{Change, Follower, RemoteStore, StoreError};

/// Used by the attributes.
#[doc(hidden)]
#[path = "attributes.rs"]
pub mod __private;

/// Used unless the application provides its own.
#[provides(default, keep)]
pub fn caches(
    settings: Settings<CacheSettings>,
    remote: Option<Arc<dyn RemoteStore>>,
    extension: Extension,
) -> Result<Caches, CacheError> {
    Caches::for_application(&settings, remote, &extension)
}

scafra::module!();
