use scafra::prelude::*;

use crate::{routes::Order, settings::PostSettings};

pub trait Orders: Send + Sync {
    fn count(&self) -> usize;
}

#[service]
pub struct OrdersInMemory {
    #[state]
    orders: std::sync::Mutex<Vec<Order>>,
}

impl Orders for OrdersInMemory {
    fn count(&self) -> usize {
        self.orders.lock().map_or(0, |orders| orders.len())
    }
}

#[service]
pub struct Postman {
    shelves: Arc<crate::stock::Shelves>,
}

impl Postman {
    fn free(&self) -> u32 {
        self.shelves.free()
    }
}

// [service]
#[service]
pub struct OrderReport {
    orders: Arc<dyn Orders>, // the one type that implements the trait
    postman: Arc<Postman>,
    settings: Settings<PostSettings>,
}
// [/service]

impl OrderReport {
    pub fn text(&self) -> String {
        let (sender, free) = (&self.settings.sender, self.postman.free());
        format!(
            "{sender}: {} orders, {free} places free",
            self.orders.count()
        )
    }
}

// [provides]
#[provides]
pub fn client() -> reqwest::Client {
    reqwest::Client::new()
}
// [/provides]

// [qualifier]
pub struct Primary;

#[provides]
#[qualifier(Primary)]
pub fn primary() -> String {
    "primary".into()
}

#[service]
pub struct Addresses {
    #[qualifier(Primary)]
    address: Arc<String>,
}
// [/qualifier]

impl Addresses {
    pub fn first(&self) -> &str {
        &self.address
    }
}
