//! What the attributes call.

use std::future::Future;

pub use crate::caches::Key;
use crate::caches::{Cache, Caches, Value};

/// `None` without an application, where nothing is remembered.
fn cache(name: &'static str) -> Option<Cache> {
    Caches::current().map(|caches| caches.cache(name))
}

pub async fn cached<T: Value, E>(
    name: &'static str,
    key: Option<Key>,
    work: impl Future<Output = Result<T, E>>,
) -> Result<T, E> {
    match cache(name) {
        Some(cache) => cache.get_or_try_at(key, work).await,
        None => work.await,
    }
}

/// For a function that does not return a `Result`.
pub async fn cached_value<T: Value>(
    name: &'static str,
    key: Option<Key>,
    work: impl Future<Output = T>,
) -> T {
    let work = async { Ok::<_, std::convert::Infallible>(work.await) };
    match cached(name, key, work).await {
        Ok(value) => value,
        Err(never) => match never {},
    }
}

pub async fn put<T: Value>(name: &'static str, key: Option<Key>, value: &T) {
    if let Some(cache) = cache(name) {
        cache.put_at(key, value.clone()).await;
    }
}

pub async fn evict(name: &'static str, key: Option<Key>) {
    if let Some(cache) = cache(name) {
        cache.evict_at(key).await;
    }
}

pub async fn clear(name: &'static str) {
    if let Some(cache) = cache(name) {
        cache.clear().await;
    }
}
