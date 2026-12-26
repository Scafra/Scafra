use std::{any::Any, sync::Arc, time::Duration};

type AnyValue = Arc<dyn Any + Send + Sync>;

/// The values in the memory of this process. They keep their type, so nothing
/// is written as text and read again.
#[derive(Clone)]
pub(crate) struct Local(moka::future::Cache<String, AnyValue>);

impl Local {
    pub(crate) fn new(most: u64, ttl: Duration) -> Self {
        let values = moka::future::Cache::builder()
            .max_capacity(most)
            .time_to_live(ttl)
            .build();
        Self(values)
    }

    pub(crate) async fn get<T: Clone + 'static>(&self, key: &str) -> Option<T> {
        self.0.get(key).await?.downcast_ref::<T>().cloned()
    }

    pub(crate) async fn put<T: Send + Sync + 'static>(&self, key: &str, value: T) {
        self.0.insert(key.to_owned(), Arc::new(value)).await;
    }

    pub(crate) async fn remove(&self, key: &str) {
        self.0.invalidate(key).await;
    }

    pub(crate) fn clear(&self) {
        self.0.invalidate_all();
    }

    pub(crate) async fn count(&self) -> u64 {
        self.0.run_pending_tasks().await;
        self.0.entry_count()
    }

    /// Without waiting, so it can be a little behind.
    pub(crate) fn estimate(&self) -> u64 {
        self.0.entry_count()
    }
}
