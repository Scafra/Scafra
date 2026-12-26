//! Prices from the database that are remembered.

use std::{
    sync::atomic::{AtomicU32, Ordering},
    time::Duration,
};

use scafra::prelude::*;
use scafra_cache::{cache_evict, cache_put, cached};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Id)]
pub struct PriceId(pub i64);

#[derive(Debug, Clone, PartialEq, Entity, Serialize, Deserialize, Schema)]
#[entity(table = "prices")]
pub struct Price {
    #[id]
    pub id: PriceId,
    pub amount: i64,
}

#[repository]
pub trait PriceTable: Crud<Price, PriceId> {}

#[service]
pub struct Catalog {
    table: Arc<dyn PriceTable>,
    #[state]
    pub reads: AtomicU32,
}

impl Catalog {
    #[cached("prices", key = id)]
    pub async fn price(&self, id: PriceId) -> Result<Option<Price>, DataError> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        // So that callers meet each other here.
        std::thread::sleep(Duration::from_millis(1));
        self.table.find(&id).await
    }

    /// All arguments are the key.
    #[cached("labels")]
    pub async fn label(&self, id: PriceId, currency: &str) -> String {
        let reads = 1 + self.reads.fetch_add(1, Ordering::SeqCst);
        format!("{} {currency} ({reads})", id.0)
    }

    #[transactional]
    #[cache_evict("prices", key = price.id)]
    pub async fn change(&self, price: Price, fails: bool) -> Result<i64, DataError> {
        let id = price.id;
        self.table.update(&price).await?;
        let seen = self.price(id).await?.map_or(0, |price| price.amount);
        if fails {
            return Err(DataError::Other("the change is undone".into()));
        }
        Ok(seen)
    }

    #[cache_put("prices", key = id)]
    pub async fn refresh(&self, id: PriceId) -> Result<Option<Price>, DataError> {
        self.table.find(&id).await
    }
}

#[get("/catalog/{id}")]
async fn price(catalog: Arc<Catalog>, id: Path<i64>) -> Result<Json<Price>> {
    let price = catalog.price(PriceId(*id)).await?;
    price.map(Json).ok_or(AppError::NotFound)
}

#[get("/catalog/{id}/label")]
async fn label(catalog: Arc<Catalog>, id: Path<i64>) -> String {
    catalog.label(PriceId(*id), "DKK").await
}

/// Answers what a reader in the same transaction saw.
#[put("/changes/{fails}")]
async fn change(catalog: Arc<Catalog>, fails: Path<bool>, price: Json<Price>) -> Result<Json<i64>> {
    let id = price.id;
    let seen = catalog.change(price.0, *fails).await;
    if seen.is_err() {
        catalog.refresh(id).await?;
    }
    Ok(Json(seen?))
}

#[get("/reads")]
async fn reads(catalog: Arc<Catalog>) -> Json<u32> {
    Json(catalog.reads.load(Ordering::SeqCst))
}
