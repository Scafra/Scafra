//! What was bought.

use scafra::{
    data::chrono::{DateTime, Utc},
    prelude::*,
};
use serde::{Deserialize, Serialize};

use crate::settings::kroner;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, DbEnum)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    /// Waits for the payment. The products are kept for it.
    Pending,
    Paid,
    Shipped,
    /// Nobody paid, so the products are for sale again.
    Expired,
}

impl Status {
    pub fn title(self) -> &'static str {
        match self {
            Self::Pending => "Not paid",
            Self::Paid => "Paid",
            Self::Shipped => "Sent",
            Self::Expired => "Expired",
        }
    }
}

#[derive(Debug, Clone, Entity)]
#[entity(table = "orders")]
pub struct Order {
    #[id]
    pub id: i64,
    pub secret: String,
    pub status: Status,
    pub name: String,
    pub email: String,
    pub address: String,
    pub postcode: String,
    pub city: String,
    pub delivery_cents: i64,
    pub total_cents: i64,
    #[created_at]
    pub created_at: DateTime<Utc>,
}

impl Order {
    /// What people call it.
    pub fn number(&self) -> i64 {
        1000 + self.id
    }

    pub fn path(&self) -> String {
        format!("/orders/{}", self.secret)
    }

    pub fn total(&self) -> String {
        kroner(self.total_cents)
    }

    pub fn delivery(&self) -> String {
        match self.delivery_cents {
            0 => "Free".to_owned(),
            cents => kroner(cents),
        }
    }

    pub fn date(&self) -> String {
        self.created_at.format("%-d %B %Y, %H:%M UTC").to_string()
    }

    pub fn is_pending(&self) -> bool {
        self.status == Status::Pending
    }

    pub fn is_paid(&self) -> bool {
        self.status == Status::Paid
    }
}

#[derive(Debug, Clone, Entity)]
#[entity(table = "order_lines")]
pub struct OrderLine {
    #[id]
    pub id: i64,
    pub order_id: i64,
    pub product_id: i64,
    pub name: String,
    pub price_cents: i64,
    pub quantity: i64,
}

impl OrderLine {
    pub fn price(&self) -> String {
        kroner(self.price_cents * self.quantity)
    }
}

#[repository]
pub trait Orders: Crud<Order, i64> {
    #[query("select * from orders where secret = :secret")]
    async fn by_secret(&self, secret: &str) -> Result<Option<Order>, DataError>;

    /// Changes nothing when the order has moved on.
    #[query("update orders set status = :to where id = :id and status = :from")]
    async fn change(&self, id: i64, from: Status, to: Status) -> Result<u64, DataError>;

    #[query(
        "select * from orders where status = 'pending' and created_at < :before
         order by id limit 100"
    )]
    async fn unpaid(&self, before: DateTime<Utc>) -> Result<Vec<Order>, DataError>;

    #[query("select * from orders order by id desc limit 100")]
    async fn latest(&self) -> Result<Vec<Order>, DataError>;
}

#[repository]
pub trait OrderLines: Crud<OrderLine, i64> {
    #[query("select * from order_lines where order_id = :order order by id")]
    async fn of(&self, order: i64) -> Result<Vec<OrderLine>, DataError>;
}

/// Something happened that a customer should hear about. See `letters.rs`.
#[derive(Clone)]
pub struct OrderPaid {
    pub order: Order,
}

#[derive(Clone)]
pub struct OrderShipped {
    pub order: Order,
}
