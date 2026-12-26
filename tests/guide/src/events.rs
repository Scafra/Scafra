use std::sync::atomic::{AtomicU64, Ordering};

use scafra::prelude::*;

#[service]
pub struct Tally {
    #[state]
    pub orders: AtomicU64,
}

// [events]
#[derive(Clone)]
pub struct OrderPlaced {
    pub id: i64,
}

#[service]
pub struct Checkout {
    events: Events,
}

impl Checkout {
    pub async fn finish(&self, id: i64) -> Result<()> {
        self.events.publish(OrderPlaced { id }).await?;
        Ok(())
    }
}

#[on_event]
async fn count(order: &OrderPlaced, tally: Arc<Tally>) -> Result<(), DataError> {
    tally.orders.fetch_max(order.id as u64, Ordering::Relaxed);
    Ok(())
}
// [/events]
