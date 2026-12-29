//! A function that asks another service, whose circuit can be open.

use std::sync::Mutex;

use scafra::prelude::*;
use scafra_client::{http_client, ClientError};
use scafra_messaging::{on_message, Message, Messages};
use serde::{Deserialize, Serialize};

#[http_client("stock")]
pub trait Stock {
    #[get("/stock/{item}")]
    async fn count(&self, item: Path<String>) -> Result<Json<u32>, ClientError>;
}

/// Somebody wants to know how much there is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Message)]
#[message("stock.asked", key = item)]
pub struct StockAsked {
    pub item: String,
    pub number: u32,
}

/// The item and the number of each message that was handled, in order. One
/// test sends these messages.
pub static HANDLED: Mutex<Vec<(String, u32)>> = Mutex::new(Vec::new());

/// `local` needs no other service.
#[on_message(retries = 3)]
async fn ask_stock(asked: &StockAsked, stock: Arc<dyn Stock>) -> Result<(), ClientError> {
    if asked.item != "local" {
        stock.count(Path(asked.item.clone())).await?;
    }
    HANDLED.lock().unwrap().push((asked.item.clone(), asked.number));
    Ok(())
}

#[post("/stock")]
async fn ask(messages: Messages, asked: Json<StockAsked>) -> Result<()> {
    Ok(messages.send(&asked.0).await?)
}
