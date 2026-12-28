use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        Mutex,
    },
};

use scafra::prelude::*;
use scafra_messaging::{on_message, received, Unusable};
use serde::Serialize;

use crate::shop::OrderPlaced;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Id)]
pub struct ReservationId(pub i64);

#[derive(Debug, Clone, Entity, Serialize)]
#[entity(table = "reservations")]
pub struct Reservation {
    #[id]
    pub id: ReservationId,
    pub order_id: i64,
    pub amount: i64,
}

#[repository]
pub trait Reservations: Crud<Reservation, ReservationId> {
    #[query("select count(*) from reservations where order_id = :order")]
    async fn of(&self, order: i64) -> Result<i64, DataError>;
}

/// For a test that looks after the application has stopped.
pub static SLOW_STARTED: AtomicU32 = AtomicU32::new(0);
pub static SLOW_DONE: AtomicU32 = AtomicU32::new(0);

#[service]
pub struct Seen {
    #[state]
    pub calls: AtomicU32,
    #[state]
    pub counted: AtomicU32,
    /// Stops after the work, and before the message is confirmed.
    #[state]
    pub fail_after: AtomicBool,
    /// The amounts of each item, in the order they came.
    #[state]
    pub amounts: Mutex<HashMap<String, Vec<i64>>>,
}

/// An order is reserved once, however often the message comes.
#[on_message(concurrency = 4, retries = 2, once)]
async fn reserve(
    order: &OrderPlaced,
    reservations: Arc<dyn Reservations>,
    seen: Arc<Seen>,
) -> Result<(), Error> {
    seen.calls.fetch_add(1, Ordering::SeqCst);
    match order.item.as_str() {
        "nothing" => return Err(Unusable::new("there is no such item").into()),
        "broken" => return Err("the shelf is broken".into()),
        "slow" => {
            SLOW_STARTED.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            SLOW_DONE.fetch_add(1, Ordering::SeqCst);
        }
        // Long enough for a test to stop the process in the middle.
        "long" => tokio::time::sleep(std::time::Duration::from_secs(2)).await,
        "bomb" => panic!("the box exploded"),
        "second" if received().is_none_or(|message| message.attempt < 2) => {
            return Err("not the first time".into());
        }
        _ => {}
    }
    reservations
        .insert(Reservation {
            id: ReservationId(0),
            order_id: order.id.0,
            amount: order.amount,
        })
        .await?;
    if seen.fail_after.swap(false, Ordering::SeqCst) {
        return Err("stopped after the work".into());
    }
    Ok(())
}

type Error = Box<dyn std::error::Error + Send + Sync>;

/// Another group gets every message too.
#[on_message]
async fn count_orders(order: &OrderPlaced, seen: Arc<Seen>) {
    // The first ones are slow, so they would be last without an order.
    let wait = u64::try_from(10 - order.amount.clamp(0, 10)).unwrap_or(0);
    tokio::time::sleep(std::time::Duration::from_millis(wait)).await;
    let mut amounts = seen.amounts.lock().unwrap();
    let list = amounts.entry(order.item.clone()).or_default();
    list.push(order.amount);
    seen.counted.fetch_add(1, Ordering::SeqCst);
}

#[get("/reservations/{order}")]
async fn reservations(table: Arc<dyn Reservations>, order: Path<i64>) -> Result<Json<i64>> {
    Ok(Json(table.of(*order).await?))
}

#[derive(Debug, Serialize, serde::Deserialize)]
pub struct Summary {
    pub calls: u32,
    pub counted: u32,
    pub amounts: HashMap<String, Vec<i64>>,
}

#[get("/seen")]
async fn seen(seen: Arc<Seen>) -> Json<Summary> {
    Json(Summary {
        calls: seen.calls.load(Ordering::SeqCst),
        counted: seen.counted.load(Ordering::SeqCst),
        amounts: seen.amounts.lock().unwrap().clone(),
    })
}

#[post("/fail-after")]
async fn fail_after(seen: Arc<Seen>) {
    seen.fail_after.store(true, Ordering::SeqCst);
}
