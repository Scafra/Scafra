//! A second database, told apart by a type.

use scafra::{
    data::{Databases, Migrations},
    prelude::*,
};
use serde::Serialize;

use crate::orders::OrderPlaced;

pub struct Reporting;

#[provides]
#[qualifier(Reporting)]
pub async fn reporting(databases: Databases) -> Result<Db, DataError> {
    let migrations: Migrations = scafra::migrations!("reporting");
    databases.open_with("reporting", &migrations).await
}

#[derive(Debug, Clone, PartialEq, Entity)]
#[entity(table = "sales", migrations = "reporting")]
pub struct Sale {
    #[id]
    pub id: i64,
    pub customer: String,
    pub total: i64,
}

#[derive(Debug, Serialize, Row, Schema)]
pub struct Totals {
    pub sales: i64,
    pub total: i64,
}

#[repository(migrations = "reporting")]
#[qualifier(Reporting)]
pub trait Sales: Crud<Sale, i64> {
    #[query("select count(*) as sales, coalesce(sum(total), 0) as total from sales")]
    async fn totals(&self) -> Result<Totals, DataError>;
}

/// The other database is not part of the transaction, so this waits for it.
#[on_event(after_commit)]
async fn record(event: &OrderPlaced, sales: Arc<dyn Sales>) -> Result<(), DataError> {
    let sale = Sale {
        id: 0,
        customer: event.order.customer.clone(),
        total: event.order.total,
    };
    sales.insert(sale).await?;
    Ok(())
}

#[derive(Default)]
#[service]
pub struct Mailbox {
    #[state]
    sent: std::sync::Mutex<Vec<String>>,
}

impl Mailbox {
    pub fn sent(&self) -> Vec<String> {
        self.sent.lock().unwrap().clone()
    }
}

#[on_event(background)]
async fn send_mail(event: &OrderPlaced, mailbox: Arc<Mailbox>) {
    mailbox
        .sent
        .lock()
        .unwrap()
        .push(event.order.customer.clone());
}

#[get("/sales")]
async fn totals(sales: Arc<dyn Sales>) -> Result<Json<Totals>> {
    Ok(Json(sales.totals().await?))
}

#[get("/mails")]
async fn mails(mailbox: Arc<Mailbox>) -> Json<Vec<String>> {
    Json(mailbox.sent())
}

#[get("/stock/free")]
async fn free(shelves: Arc<crate::stock::Shelves>) -> Json<u32> {
    Json(shelves.free())
}
