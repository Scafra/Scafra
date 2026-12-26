use std::sync::atomic::{AtomicI64, Ordering};

use scafra::prelude::*;
use scafra_messaging::{on_message, Message, Messages};
use serde::{Deserialize, Serialize};

#[service]
pub struct Reserved {
    #[state]
    pub total: AtomicI64,
}

// [messages]
#[derive(Serialize, Deserialize, Message)]
#[message("orders.placed", key = id)]
pub struct OrderPlaced {
    pub id: i64,
    pub total: i64,
}

#[service]
pub struct Sender {
    messages: Messages,
}

impl Sender {
    #[transactional]
    pub async fn placed(&self, id: i64, total: i64) -> Result<(), DataError> {
        // Saved with the transaction, and sent after it.
        self.messages.send(&OrderPlaced { id, total }).await?;
        Ok(())
    }
}

#[on_message(concurrency = 4, retries = 5, once)]
async fn reserve(order: &OrderPlaced, reserved: Arc<Reserved>) -> Result<(), DataError> {
    reserved.total.fetch_add(order.total, Ordering::Relaxed);
    Ok(())
}
// [/messages]
