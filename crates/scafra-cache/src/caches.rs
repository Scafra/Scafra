use std::{
    collections::BTreeMap,
    future::Future,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, OnceLock, PoisonError, RwLock, Weak,
    },
    time::Duration,
};

use scafra::{
    extension::{after_commit, in_transaction, Extension},
    foundation::metrics::{Counter, Metrics},
    reports::{Input, Report},
    resilience::{CircuitBreaker, Guard, Policy, Retry},
};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::json;

use crate::{
    flights::{Flights, Turn},
    local::Local,
    CacheSettings, Change, RemoteStore, StoreError, StoreKind,
};

const STORE: Policy = Policy {
    retry: Retry::NEVER,
    circuit: Some(CircuitBreaker {
        failures: 5,
        open: Duration::from_secs(5),
    }),
    concurrency: None,
};

/// Why a cache cannot be used.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum CacheError {
    /// The configuration asks for Redis, and `scafra-redis` is not there.
    #[error(
        "`cache.store: redis` and `layered` need the crate `scafra-redis` with the feature `cache`"
    )]
    NoRedis,
    /// A limit in the configuration is not valid.
    #[error(
        "`ttl_seconds`, `local_ttl_seconds` and `max_entries` of the cache `{0}` are at least 1"
    )]
    Limits(String),
}

/// Every cache of the application.
#[derive(Clone)]
pub struct Caches(Arc<All>);

struct All {
    settings: CacheSettings,
    remote: Option<Arc<dyn RemoteStore>>,
    metrics: Arc<Metrics>,
    requests: Counter,
    /// A store that does not answer is not asked by every request.
    guard: Arc<Guard>,
    known: RwLock<BTreeMap<&'static str, Cache>>,
}

impl std::fmt::Debug for Caches {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Caches").finish_non_exhaustive()
    }
}

impl Caches {
    /// Makes the caches that the configuration describes.
    pub fn new(
        settings: CacheSettings,
        remote: Option<Arc<dyn RemoteStore>>,
        metrics: &Arc<Metrics>,
    ) -> Result<Self, CacheError> {
        let common = settings.ttl_seconds.min(settings.local_ttl_seconds);
        let default = [("*", (common, settings.max_entries))];
        let own = settings.caches.iter().map(|(name, one)| {
            let ttl = one.ttl_seconds.unwrap_or(settings.ttl_seconds);
            let ttl = ttl.min(one.local_ttl_seconds.unwrap_or(settings.local_ttl_seconds));
            let most = one.max_entries.unwrap_or(settings.max_entries);
            (name.as_str(), (ttl, most))
        });
        for (name, (ttl, most)) in default.into_iter().chain(own) {
            if ttl == 0 || most == 0 {
                return Err(CacheError::Limits(name.to_owned()));
            }
        }
        let is_layered = settings.uses(StoreKind::Layered);
        if (is_layered || settings.uses(StoreKind::Redis)) && remote.is_none() {
            return Err(CacheError::NoRedis);
        }
        let caches = Self(Arc::new(All {
            requests: metrics.counter(
                "scafra.cache.requests",
                "Questions to a cache: hit, miss, or error when the store does not answer.",
            ),
            guard: metrics.guard("cache.redis", STORE),
            metrics: Arc::clone(metrics),
            settings,
            remote,
            known: RwLock::default(),
        }));
        if let Some(remote) = caches.0.remote.as_ref().filter(|_| is_layered) {
            let all = Arc::downgrade(&caches.0);
            remote.follow(Box::new(move |change| {
                Box::pin(Self::changed_elsewhere(all.clone(), change))
            }));
        }
        Ok(caches)
    }

    /// Another instance removed or replaced something.
    async fn changed_elsewhere(all: Weak<All>, change: Change) {
        let Some(all) = all.upgrade() else { return };
        let (name, key) = match &change {
            Change::Value { cache, key } => (Some(cache.as_str()), Some(key.as_str())),
            Change::Cache { cache } => (Some(cache.as_str()), None),
            Change::Unknown => (None, None),
        };
        let caches = {
            let known = all.known.read().unwrap_or_else(PoisonError::into_inner);
            let meant = known
                .values()
                .filter(|cache| name.is_none_or(|name| name == cache.0.name));
            meant.cloned().collect::<Vec<_>>()
        };
        for cache in caches {
            cache.drop_near(key).await;
        }
    }

    pub(crate) fn for_application(
        settings: &CacheSettings,
        remote: Option<Arc<dyn RemoteStore>>,
        extension: &Extension,
    ) -> Result<Self, CacheError> {
        let caches = Self::new(settings.clone(), remote, extension.metrics())?;
        extension.share(caches.clone());
        extension.report(caches.report());
        Ok(caches)
    }

    /// The caches of the application that the running work belongs to.
    pub(crate) fn current() -> Option<Self> {
        scafra::foundation::current::application()?.get()
    }

    /// The cache with this name, which is made when it is first used.
    pub fn cache(&self, name: &'static str) -> Cache {
        if let Some(cache) = self.known().get(name) {
            return cache.clone();
        }
        let mut known = self.0.known.write().unwrap_or_else(PoisonError::into_inner);
        known.entry(name).or_insert_with(|| self.make(name)).clone()
    }

    fn known(&self) -> std::sync::RwLockReadGuard<'_, BTreeMap<&'static str, Cache>> {
        self.0.known.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn make(&self, name: &'static str) -> Cache {
        let all = &self.0.settings;
        let own = all.caches.get(name).cloned().unwrap_or_default();
        let ttl = Duration::from_secs(own.ttl_seconds.unwrap_or(all.ttl_seconds));
        let near_ttl = own.local_ttl_seconds.unwrap_or(all.local_ttl_seconds);
        let (near_ttl, far) = match own.store.unwrap_or(all.store) {
            StoreKind::Local => (Some(ttl), None),
            StoreKind::Redis => (None, self.0.remote.clone()),
            StoreKind::Layered => (
                Some(ttl.min(Duration::from_secs(near_ttl))),
                self.0.remote.clone(),
            ),
        };
        let near = near_ttl.map(|ttl| {
            let local = Local::new(own.max_entries.unwrap_or(all.max_entries), ttl);
            let measured = local.clone();
            self.0.metrics.register_gauge(
                "scafra.cache.entries",
                "Values in the memory of this process.",
                &[("cache", name)],
                move || measured.estimate() as f64,
            );
            local
        });
        Cache(Arc::new(State {
            name,
            is_enabled: own.enabled.unwrap_or(all.enabled),
            ttl,
            near,
            far,
            key_type: OnceLock::new(),
            flights: Arc::default(),
            changes: AtomicU64::new(0),
            hits: AtomicU64::new(0),
            near_hits: AtomicU64::new(0),
            misses: AtomicU64::new(0),
            errors: AtomicU64::new(0),
            last_error: Mutex::default(),
            requests: self.0.requests.clone(),
            guard: Arc::clone(&self.0.guard),
        }))
    }

    fn report(&self) -> Report {
        let (read, cleared) = (self.clone(), self.clone());
        Report::new("caches", "Caches", move || {
            let caches = read.clone();
            async move {
                let known = caches.known().values().cloned().collect::<Vec<_>>();
                let mut all = Vec::new();
                for cache in known {
                    all.push(cache.describe().await);
                }
                json!(all)
            }
        })
        .action_with("clear", "Clear", Input::Row("name".into()), move |input| {
            let name = input["name"].as_str().unwrap_or_default().to_owned();
            let cache = cleared.known().get(name.as_str()).cloned();
            async move {
                let cache = cache.ok_or("write {\"name\": \"prices\"}")?;
                cache.clear_now().await.map_err(|error| error.to_string())?;
                Ok(json!({"name": name, "cleared": true}))
            }
        })
    }
}

/// A place for the results of one function. Clones share it.
#[derive(Clone)]
pub struct Cache(Arc<State>);

struct State {
    name: &'static str,
    is_enabled: bool,
    ttl: Duration,
    /// The memory of this process. It is asked first.
    near: Option<Local>,
    /// What all instances share.
    far: Option<Arc<dyn RemoteStore>>,
    /// The first type of key that was used.
    key_type: OnceLock<String>,
    flights: Arc<Flights>,
    /// Goes up when something is removed. What was calculated before that is
    /// not stored, because it can be the old value.
    changes: AtomicU64,
    hits: AtomicU64,
    near_hits: AtomicU64,
    misses: AtomicU64,
    errors: AtomicU64,
    last_error: Mutex<Option<String>>,
    requests: Counter,
    guard: Arc<Guard>,
}

impl std::fmt::Debug for Cache {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Cache")
            .field("name", &self.0.name)
            .finish_non_exhaustive()
    }
}

/// The key of one value, made from a value with a type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    text: String,
    /// The name of its type, where borrowed and owned are the same.
    kind: String,
}

impl Key {
    /// `None` when the value cannot be written as text, such as a map with
    /// structs as its keys. The tenant of the running work is part of the key.
    pub fn of<K: Serialize + ?Sized>(value: &K) -> Option<Self> {
        let kind = std::any::type_name::<K>().replace('&', "");
        let mut text = serde_json::to_string(value).ok()?;
        // Two customers may have the same key, and never the same result. The
        // name has no `/`, and JSON does not begin with a name and a `/`.
        if let Some(customer) = scafra::foundation::current::customer() {
            text = format!("{customer}/{text}");
        }
        Some(Self {
            text,
            kind: kind.replace("alloc::string::String", "str"),
        })
    }
}

/// Values that can be in a shared store too, so that the configuration alone
/// says where they are.
pub trait Value: Clone + Serialize + DeserializeOwned + Send + Sync + 'static {}
impl<T: Clone + Serialize + DeserializeOwned + Send + Sync + 'static> Value for T {}

impl Cache {
    /// The name in the configuration and in the metrics.
    pub fn name(&self) -> &'static str {
        self.0.name
    }

    /// The value for a key, if there is one that is not too old.
    pub async fn get<T: Value>(&self, key: &(impl Serialize + ?Sized)) -> Option<T> {
        self.find(&self.key(key)?).await
    }

    /// Remembers a value. In a transaction that is done after the commit.
    pub async fn put<T: Value>(&self, key: &(impl Serialize + ?Sized), value: T) {
        self.put_at(Key::of(key), value).await;
    }

    pub(crate) async fn put_at<T: Value>(&self, key: Option<Key>, value: T) {
        let Some(key) = key.and_then(|key| self.checked(key)) else {
            return;
        };
        // Until then the old value is wrong for this transaction.
        self.forget(&key).await;
        let cache = self.clone();
        after_commit(async move {
            cache.store(&key, value).await;
            cache.announce(Change::value(cache.0.name, &key.text)).await;
        })
        .await;
    }

    /// Removes a value, now and when the transaction has been committed.
    pub async fn evict(&self, key: &(impl Serialize + ?Sized)) {
        self.evict_at(Key::of(key)).await;
    }

    pub(crate) async fn evict_at(&self, key: Option<Key>) {
        let Some(key) = key.and_then(|key| self.checked(key)) else {
            return;
        };
        self.forget(&key).await;
        if in_transaction() {
            let cache = self.clone();
            after_commit(async move { cache.forget(&key).await }).await;
        }
    }

    /// Removes every value, now and when the transaction has been committed.
    pub async fn clear(&self) {
        let _ = self.clear_now().await;
        if in_transaction() {
            let cache = self.clone();
            after_commit(async move {
                let _ = cache.clear_now().await;
            })
            .await;
        }
    }

    /// The value for a key, or the result of `work`, which is remembered when
    /// it is `Ok`.
    pub async fn get_or_try<T: Value, E>(
        &self,
        key: &(impl Serialize + ?Sized),
        work: impl Future<Output = Result<T, E>>,
    ) -> Result<T, E> {
        self.get_or_try_at(Key::of(key), work).await
    }

    pub(crate) async fn get_or_try_at<T: Value, E>(
        &self,
        key: Option<Key>,
        work: impl Future<Output = Result<T, E>>,
    ) -> Result<T, E> {
        let Some(key) = key.and_then(|key| self.checked(key)) else {
            return work.await;
        };
        // A transaction sees its own changes, and nobody else may see them yet.
        if in_transaction() {
            return work.await;
        }
        if let Some(value) = self.find(&key).await {
            return Ok(value);
        }
        match self.0.flights.turn(&key.text).await {
            Turn::Yours(flight) => {
                let before = self.0.changes.load(Ordering::Acquire);
                let result = work.await;
                let stored = match &result {
                    Ok(value) if self.0.changes.load(Ordering::Acquire) == before => {
                        self.store(&key, value.clone()).await
                    }
                    _ => false,
                };
                flight.finish(stored);
                result
            }
            Turn::Ready => match self.look(&key).await {
                Some(value) => Ok(value),
                None => work.await,
            },
            Turn::Alone => work.await,
        }
    }

    /// `None` turns the cache off for this call.
    fn key(&self, value: &(impl Serialize + ?Sized)) -> Option<Key> {
        self.checked(Key::of(value)?)
    }

    fn checked(&self, key: Key) -> Option<Key> {
        if !self.0.is_enabled {
            return None;
        }
        let first = self.0.key_type.get_or_init(|| key.kind.clone());
        if *first != key.kind {
            tracing::error!(
                cache = self.0.name,
                first,
                other = key.kind,
                "one cache is used with two types of keys, so a value is never found or removed"
            );
            debug_assert!(
                false,
                "the cache `{}` has keys of the types `{first}` and `{}`",
                self.0.name, key.kind
            );
            return None;
        }
        Some(key)
    }

    fn count(&self, outcome: &'static str, number: &AtomicU64) {
        number.fetch_add(1, Ordering::Relaxed);
        self.0
            .requests
            .add(1, &[("cache", self.0.name), ("outcome", outcome)]);
    }

    /// The function runs as if there was no cache. The text of the error can
    /// have an address, so it is only in the log and in the report.
    fn failed(&self, error: &StoreError) {
        self.count("error", &self.0.errors);
        let text = error.to_string();
        let mut last = self
            .0
            .last_error
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        // One line for each new reason, and not one for each request.
        if last.as_ref() != Some(&text) {
            tracing::warn!(cache = self.0.name, error = %text, "the cache does not answer, and is not used");
            *last = Some(text);
        }
    }

    async fn ask<T, F>(&self, question: impl FnMut() -> F) -> Result<T, StoreError>
    where
        F: Future<Output = Result<T, StoreError>>,
    {
        self.0.guard.run(question, |_| true).await
    }

    async fn find<T: Value>(&self, key: &Key) -> Option<T> {
        let value = self.look(key).await;
        match value {
            Some(_) => self.count("hit", &self.0.hits),
            None => self.count("miss", &self.0.misses),
        }
        value
    }

    async fn look<T: Value>(&self, key: &Key) -> Option<T> {
        if let Some(near) = &self.0.near {
            if let Some(value) = near.get(&key.text).await {
                self.0.near_hits.fetch_add(1, Ordering::Relaxed);
                return Some(value);
            }
        }
        let far = self.0.far.as_ref()?;
        let before = self.0.changes.load(Ordering::Acquire);
        match self.ask(|| far.get(self.0.name, &key.text)).await {
            Ok(value) => {
                // A value that another version of the application wrote can
                // have another form. It is calculated again.
                let value: T = serde_json::from_slice(&value?).ok()?;
                self.keep_near(key, value.clone(), before).await;
                Some(value)
            }
            Err(error) => {
                self.failed(&error);
                None
            }
        }
    }

    /// Remembers a value in this process, unless something was removed since
    /// `before`. It is looked at after the value is there: whoever removes one
    /// changes the number first, so one of the two always sees the other.
    async fn keep_near<T: Value>(&self, key: &Key, value: T, before: u64) {
        let Some(near) = &self.0.near else { return };
        near.put(&key.text, value).await;
        if self.0.changes.load(Ordering::Acquire) != before {
            near.remove(&key.text).await;
        }
    }

    /// Something was removed or replaced by another instance.
    async fn drop_near(&self, key: Option<&str>) {
        self.0.changes.fetch_add(1, Ordering::AcqRel);
        match (&self.0.near, key) {
            (Some(near), Some(key)) => near.remove(key).await,
            (Some(near), None) => near.clear(),
            (None, _) => {}
        }
    }

    /// Tells the other instances to forget what they have in memory.
    async fn announce(&self, change: Change) {
        if let (Some(_), Some(far)) = (&self.0.near, &self.0.far) {
            if let Err(error) = self.ask(|| far.announce(&change)).await {
                self.failed(&error);
            }
        }
    }

    async fn store<T: Value>(&self, key: &Key, value: T) -> bool {
        let before = self.0.changes.load(Ordering::Acquire);
        let Some(far) = &self.0.far else {
            if let Some(near) = &self.0.near {
                near.put(&key.text, value).await;
            }
            return true;
        };
        let stored = match serde_json::to_vec(&value) {
            Ok(value) => {
                self.ask(|| far.put(self.0.name, &key.text, value.clone(), self.0.ttl))
                    .await
            }
            Err(error) => Err(error.into()),
        };
        match stored {
            Ok(()) => {
                self.keep_near(key, value, before).await;
                true
            }
            Err(error) => {
                self.failed(&error);
                false
            }
        }
    }

    async fn forget(&self, key: &Key) {
        self.0.changes.fetch_add(1, Ordering::AcqRel);
        if let Some(far) = &self.0.far {
            if let Err(error) = self.ask(|| far.remove(self.0.name, &key.text)).await {
                self.failed(&error);
            }
        }
        // After the shared store, or a reader puts the old value back.
        self.drop_near(Some(&key.text)).await;
        self.announce(Change::value(self.0.name, &key.text)).await;
    }

    async fn clear_now(&self) -> Result<(), StoreError> {
        self.0.changes.fetch_add(1, Ordering::AcqRel);
        let mut cleared = Ok(());
        if let Some(far) = &self.0.far {
            cleared = self.ask(|| far.clear(self.0.name)).await;
            if let Err(error) = &cleared {
                self.failed(error);
            }
        }
        self.drop_near(None).await;
        self.announce(Change::Cache {
            cache: self.0.name.to_owned(),
        })
        .await;
        cleared
    }

    async fn describe(&self) -> serde_json::Value {
        let state = &self.0;
        let number = |number: &AtomicU64| number.load(Ordering::Relaxed);
        let (hits, misses) = (number(&state.hits), number(&state.misses));
        let entries = match &state.near {
            Some(near) => Some(near.count().await),
            None => None,
        };
        let store = match (&state.near, &state.far) {
            (Some(_), Some(_)) => "layered",
            (None, Some(_)) => "redis",
            (_, None) => "local",
        };
        let rate = (hits + misses > 0).then(|| hits * 100 / (hits + misses));
        json!({
            "name": state.name,
            "store": store,
            "enabled": state.is_enabled,
            "ttlSeconds": state.ttl.as_secs(),
            "entries": entries,
            "hits": hits,
            "hitsInMemory": number(&state.near_hits),
            "misses": misses,
            "hitPercent": rate,
            "errors": number(&state.errors),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicU32;

    use super::*;

    fn cache() -> Cache {
        let caches = Caches::new(CacheSettings::default(), None, &Arc::default());
        caches.unwrap().cache("prices")
    }

    #[tokio::test]
    async fn a_hundred_callers_share_one_calculation() {
        let (cache, runs) = (cache(), Arc::new(AtomicU32::new(0)));
        let callers = (0..100).map(|_| {
            let (cache, runs) = (cache.clone(), Arc::clone(&runs));
            tokio::spawn(async move {
                let work = async {
                    runs.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    Ok::<_, ()>(42)
                };
                cache.get_or_try(&7, work).await
            })
        });
        for caller in callers.collect::<Vec<_>>() {
            assert_eq!(caller.await.unwrap(), Ok(42));
        }
        assert_eq!(runs.load(Ordering::SeqCst), 1);
    }

    /// What two instances share, with a line between them.
    #[derive(Default)]
    struct Shared {
        values: Mutex<BTreeMap<String, Vec<u8>>>,
        followers: Mutex<Vec<(usize, crate::Follower)>>,
    }

    struct Side(usize, Arc<Shared>);

    #[async_trait::async_trait]
    impl RemoteStore for Side {
        async fn get(&self, _: &str, key: &str) -> Result<Option<Vec<u8>>, StoreError> {
            Ok(self.1.values.lock().unwrap().get(key).cloned())
        }

        async fn put(
            &self,
            _: &str,
            key: &str,
            value: Vec<u8>,
            _: Duration,
        ) -> Result<(), StoreError> {
            self.1.values.lock().unwrap().insert(key.to_owned(), value);
            Ok(())
        }

        async fn remove(&self, _: &str, key: &str) -> Result<(), StoreError> {
            self.1.values.lock().unwrap().remove(key);
            Ok(())
        }

        async fn clear(&self, _: &str) -> Result<(), StoreError> {
            self.1.values.lock().unwrap().clear();
            Ok(())
        }

        async fn announce(&self, change: &Change) -> Result<(), StoreError> {
            let calls = {
                let followers = self.1.followers.lock().unwrap();
                let others = followers.iter().filter(|(side, _)| *side != self.0);
                others
                    .map(|(_, follower)| follower(change.clone()))
                    .collect::<Vec<_>>()
            };
            for call in calls {
                call.await;
            }
            Ok(())
        }

        fn follow(&self, follower: crate::Follower) {
            self.1.followers.lock().unwrap().push((self.0, follower));
        }
    }

    fn two_instances() -> (Cache, Cache, Arc<Shared>, [Caches; 2]) {
        let shared = Arc::<Shared>::default();
        let settings = CacheSettings {
            store: StoreKind::Layered,
            ..CacheSettings::default()
        };
        let all = [0, 1].map(|side| {
            let store = Arc::new(Side(side, Arc::clone(&shared)));
            Caches::new(settings.clone(), Some(store), &Arc::default()).unwrap()
        });
        (all[0].cache("prices"), all[1].cache("prices"), shared, all)
    }

    #[tokio::test]
    async fn a_value_is_used_from_memory_until_another_instance_removes_or_replaces_it() {
        let (one, two, shared, _all) = two_instances();
        one.put(&1, 10).await;
        assert_eq!(two.get::<i32>(&1).await, Some(10));
        // Nobody asks the shared store for it any more.
        shared.values.lock().unwrap().clear();
        assert_eq!(two.get::<i32>(&1).await, Some(10));
        assert_eq!(two.0.near_hits.load(Ordering::SeqCst), 1);

        one.evict(&1).await;
        assert_eq!(two.get::<i32>(&1).await, None);

        two.put(&1, 20).await;
        assert_eq!(one.get::<i32>(&1).await, Some(20));
        two.put(&1, 30).await;
        assert_eq!(one.get::<i32>(&1).await, Some(30));

        two.clear().await;
        assert_eq!(one.get::<i32>(&1).await, None);
    }

    #[tokio::test]
    async fn missed_messages_empty_the_memory_of_every_cache() {
        let (one, two, shared, _all) = two_instances();
        one.put(&1, 10).await;
        two.get::<i32>(&1).await;
        shared.values.lock().unwrap().clear();
        let calls = {
            let followers = shared.followers.lock().unwrap();
            followers
                .iter()
                .map(|(_, follower)| follower(Change::Unknown))
                .collect::<Vec<_>>()
        };
        for call in calls {
            call.await;
        }
        assert_eq!(one.get::<i32>(&1).await, None);
        assert_eq!(two.get::<i32>(&1).await, None);
    }

    #[tokio::test]
    async fn a_value_that_was_read_before_it_was_removed_is_not_kept() {
        let (one, two, _shared, _all) = two_instances();
        let before = two.0.changes.load(Ordering::SeqCst);
        one.evict(&1).await;
        let key = Key::of(&1).unwrap();
        two.keep_near(&key, 10, before).await;
        assert_eq!(two.get::<i32>(&1).await, None);
    }

    #[tokio::test]
    async fn an_error_is_not_remembered_and_a_caller_who_leaves_is_replaced() {
        let cache = cache();
        let failed = cache.get_or_try(&1, async { Err::<u32, _>("no") }).await;
        assert_eq!(failed, Err("no"));

        let forever = cache.get_or_try(&1, std::future::pending::<Result<u32, ()>>());
        let waits = async {
            tokio::time::sleep(Duration::from_millis(5)).await;
            cache.get_or_try(&1, async { Ok::<_, ()>(5) }).await
        };
        let leaves = tokio::time::timeout(Duration::from_millis(20), forever);
        let (left, value) = tokio::join!(leaves, waits);
        assert!(left.is_err());
        assert_eq!(value, Ok(5));
    }

    #[tokio::test]
    async fn an_old_value_is_not_stored_after_it_was_removed() {
        let cache = cache();
        let work = async {
            cache.evict(&1).await;
            Ok::<_, ()>("old".to_owned())
        };
        cache.get_or_try(&1, work).await.unwrap();
        assert_eq!(cache.get::<String>(&1).await, None);
    }
}
