//! What this service needs from the catalog. Scafra writes the client.
//!
//! The types are not shared with the catalog. A field that is new there is
//! ignored here, so the two can be released apart.

use scafra::prelude::*;
use scafra_client::{http_client, ClientError};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize)]
pub struct Item {
    pub product_id: i64,
    pub quantity: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Wanted {
    pub lines: Vec<Item>,
}

#[derive(Debug, Deserialize)]
pub struct Reserved {
    pub total_cents: i64,
}

/// `clients.catalog` says where it is, and how long to wait. Both calls can be
/// repeated: the same order twice is one reservation.
#[http_client("catalog")]
pub trait Catalog {
    #[put("/reservations/{order}")]
    async fn reserve(
        &self,
        order: &str,
        wanted: Json<Wanted>,
    ) -> Result<Json<Reserved>, ClientError>;

    #[delete("/reservations/{order}")]
    async fn release(&self, order: &str) -> Result<NoContent, ClientError>;
}

/// Whether the catalog said no, and will say the same next time. After every
/// other error nobody knows if it was done, so somebody has to ask again. A
/// wrong token is one of them: the order waits until it is corrected.
pub fn is_final(error: &ClientError) -> bool {
    matches!(error.status(), Some(409 | 422))
}
