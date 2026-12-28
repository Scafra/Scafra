use std::sync::atomic::{AtomicU32, Ordering};

use scafra::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Schema)]
pub struct Tea {
    pub name: String,
    pub version: u32,
}

#[service]
pub struct Teas {
    #[state]
    version: AtomicU32,
}

impl Teas {
    async fn get(&self, _id: i64) -> Result<Tea> {
        let version = self.version.load(Ordering::Relaxed);
        let name = "Assam".to_owned();
        Ok(Tea { name, version })
    }

    async fn save(&self, tea: Tea) -> Result<Tea> {
        let version = self.version.fetch_add(1, Ordering::Relaxed) + 1;
        Ok(Tea { version, ..tea })
    }
}

// [repeated]
use scafra::web::{ETag, IfMatch}; // not in the prelude

#[get("/teas/{id}")]
#[etag] // 304 when the client has it already
async fn find(teas: Arc<Teas>, Path(id): Path<i64>) -> Result<(ETag, Json<Tea>)> {
    let tea = teas.get(id).await?;
    Ok((ETag::version(tea.version), Json(tea)))
}

#[put("/teas/{id}")]
async fn change(
    teas: Arc<Teas>,
    Path(id): Path<i64>,
    seen: IfMatch,
    Json(tea): Json<Tea>,
) -> Result<Json<Tea>> {
    seen.check(&ETag::version(teas.get(id).await?.version))?; // 412 when it was changed
    Ok(Json(teas.save(tea).await?))
}

#[post("/payments")]
#[idempotent(keep = "24h", required)] // once for each `Idempotency-Key`
async fn pay() -> Created<&'static str> {
    Created::new("paid")
}
// [/repeated]
