use std::sync::atomic::{AtomicBool, Ordering};

use scafra::prelude::*;

#[derive(Debug, thiserror::Error)]
#[error("the cache is empty")]
pub struct CacheError;

#[service]
pub struct Cache {
    #[state]
    pub warm: AtomicBool,
}

impl Cache {
    async fn fill(&self) -> Result<(), CacheError> {
        self.warm.store(true, Ordering::Relaxed);
        Ok(())
    }

    fn close(&self) {
        self.warm.store(false, Ordering::Relaxed);
    }
}

// [hooks]
#[on_start] // before the server accepts connections
async fn warm(cache: Arc<Cache>) -> Result<(), CacheError> {
    cache.fill().await
}

#[on_ready] // when the server accepts connections
async fn announce() {}

#[on_shutdown(order = 1)] // after the last request
fn stop(cache: Arc<Cache>) {
    cache.close();
}
// [/hooks]
