use scafra::prelude::*;
use serde::{Deserialize, Serialize};

// [entity]
#[derive(Debug, Clone, Serialize, Deserialize, Schema, Entity)]
#[entity(table = "orders")]
pub struct Order {
    #[id]
    pub id: i64,
    pub customer: String,
}

#[repository]
pub trait Orders: Crud<Order, i64> {
    #[query("select * from orders where customer = :customer order by id")]
    async fn by_customer(&self, customer: &str, page: Page) -> Result<Slice<Order>, DataError>;

    #[query("delete from orders where customer = ''")]
    async fn delete_abandoned(&self) -> Result<u64, DataError>;

    #[query("insert into history (order_id) values (:order)")]
    async fn record(&self, order: i64) -> Result<(), DataError>;
}
// [/entity]

#[service]
pub struct Counter {
    orders: Arc<dyn Orders>,
    db: Db,
}

impl Counter {
    // [transactional]
    #[transactional]
    pub async fn place(&self, order: Order) -> Result<Order, DataError> {
        let order = self.orders.insert(order).await?;
        self.orders.record(order.id).await?;
        Ok(order)
    }
    // [/transactional]

    // [transaction]
    pub async fn place_by_hand(&self, order: Order) -> Result<Order, DataError> {
        let tx = self.db.begin().await?;
        let order = tx
            .scope(async {
                let order = self.orders.insert(order).await?;
                self.orders.record(order.id).await?;
                Ok::<_, DataError>(order)
            })
            .await?;
        tx.commit().await?;
        Ok(order)
    }
    // [/transaction]
}

// [scheduled]
#[scheduled(cron = "0 3 * * *", timezone = "Europe/Copenhagen", lock)]
async fn clean_up(orders: Arc<dyn Orders>) -> Result<(), DataError> {
    orders.delete_abandoned().await?;
    Ok(())
}

#[scheduled(every = "30s")] // from start to start
async fn look_for_mail() {}

#[scheduled(delay = "5m")] // from the end to the next start
async fn rest() {}
// [/scheduled]
