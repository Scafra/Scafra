use std::sync::atomic::{AtomicU32, Ordering};

use scafra::{prelude::*, resilience::Rejected};
use scafra_cache::{cache_evict, cached};
use scafra_messaging::{on_message, Message};
use serde::{Deserialize, Serialize};

pub type ItemId = i64;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Price {
    pub item: ItemId,
    pub cents: u32,
}

#[derive(Debug, thiserror::Error)]
pub enum PriceError {
    #[error("the shop is closed")]
    Closed,
    #[error("there is no price")]
    Unknown,
    #[error("{0}")]
    Rejected(#[from] Rejected),
}

impl PriceError {
    fn is_temporary(&self) -> bool {
        !matches!(self, Self::Unknown)
    }
}

#[service]
pub struct Supplier {
    #[state]
    asked: AtomicU32,
}

impl Supplier {
    async fn ask(&self, item: ItemId) -> Result<Price, PriceError> {
        match self.asked.fetch_add(1, Ordering::Relaxed) {
            _ if item < 0 => Err(PriceError::Unknown),
            0 => Err(PriceError::Closed),
            cents => Ok(Price { item, cents }),
        }
    }
}

#[service]
pub struct Prices {
    supplier: Arc<Supplier>,
}

impl Prices {
    // [resilience]
    #[retry(attempts = 4, delay = "200ms", when = PriceError::is_temporary)]
    #[circuit_breaker(failures = 5, open = "30s")]
    #[concurrency(20)]
    #[fallback(last_known)]
    pub async fn price(&self, item: ItemId) -> Result<Price, PriceError> {
        self.supplier.ask(item).await
    }

    async fn last_known(&self, item: ItemId, _: PriceError) -> Result<Price, PriceError> {
        Ok(Price { item, cents: 100 })
    }
    // [/resilience]
}

#[service]
pub struct PriceList {
    prices: Arc<Prices>,
}

impl PriceList {
    // [cache]
    #[cached("prices", key = item)]
    pub async fn price(&self, item: ItemId) -> Result<Price, PriceError> {
        self.prices.price(item).await
    }

    #[cache_evict("prices", key = price.item)]
    pub async fn change(&self, price: Price) -> Result<(), PriceError> {
        self.prices.price(price.item).await.map(drop)
    }
    // [/cache]
}

/// The supplier without a fallback, for a test of messages and circuits.
#[service]
pub struct Quotes {
    supplier: Arc<Supplier>,
}

impl Quotes {
    #[circuit_breaker(failures = 1, open = "30s")]
    pub async fn quote(&self, item: ItemId) -> Result<Price, PriceError> {
        self.supplier.ask(item).await
    }
}

#[derive(Debug, Serialize, Deserialize, Message)]
#[message("prices.asked", key = item)]
pub struct PriceAsked {
    pub item: ItemId,
}

#[service]
pub struct Quoted {
    #[state]
    pub prices: AtomicU32,
}

#[on_message(retries = 2)]
async fn quote(
    asked: &PriceAsked,
    quotes: Arc<Quotes>,
    quoted: Arc<Quoted>,
) -> Result<(), PriceError> {
    quotes.quote(asked.item).await?;
    quoted.prices.fetch_add(1, Ordering::Relaxed);
    Ok(())
}
