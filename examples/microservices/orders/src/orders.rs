//! Orders, and the steps they go through.
//!
//! No transaction covers two services. Every step is therefore saved before the
//! catalog is asked: an order is `pending` until the catalog has answered, and
//! `cancelling` until it has put the products back. When an answer is lost, a job
//! asks again.

use scafra::{
    data::chrono::{DateTime, Utc},
    prelude::*,
};
use serde::{Deserialize, Serialize};

use crate::catalog::{is_final, Catalog, Item, Wanted};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, DbEnum, Schema)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Pending,
    Confirmed,
    Rejected,
    Cancelling,
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize, Entity, Schema)]
#[entity(table = "orders")]
pub struct Order {
    #[id(assigned)]
    pub id: String,
    pub customer: String,
    #[search]
    pub status: Status,
    /// Known when the order is confirmed.
    pub total_cents: Option<i64>,
    #[created_at]
    #[search]
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Entity)]
#[entity(table = "order_lines")]
pub struct Line {
    #[id]
    pub id: i64,
    pub order_id: String,
    pub product_id: i64,
    pub quantity: i64,
}

#[repository]
pub trait Orders: Crud<Order, String> {
    /// Changes nothing when the order is not `pending` any more, because the
    /// job and a request can have the same order in their hands.
    #[query(
        "update orders set status = :status, total_cents = :total
         where id = :id and status = 'pending'"
    )]
    async fn answer(&self, id: &str, status: Status, total: Option<i64>) -> Result<u64, DataError>;

    #[query("update orders set status = 'cancelling' where id = :id and status = 'confirmed'")]
    async fn begin_cancel(&self, id: &str) -> Result<u64, DataError>;

    #[query("update orders set status = 'cancelled' where id = :id and status = 'cancelling'")]
    async fn cancelled(&self, id: &str) -> Result<u64, DataError>;

    #[query(
        "select * from orders where status in ('pending', 'cancelling')
         order by created_at limit 100"
    )]
    async fn unfinished(&self) -> Result<Vec<Order>, DataError>;
}

#[repository]
pub trait Lines: Crud<Line, i64> {
    #[query("select * from order_lines where order_id = :order_id order by id")]
    async fn of(&self, order_id: &str) -> Result<Vec<Line>, DataError>;
}

#[derive(Debug, Clone, Serialize, Deserialize, Validate, Schema)]
pub struct NewLine {
    pub product_id: i64,
    #[validate(range(min = 1, max = 1000))]
    pub quantity: i64,
}

#[derive(Debug, Serialize, Deserialize, Validate, Schema)]
pub struct NewOrder {
    #[validate(email)]
    pub customer: String,
    #[validate(length(min = 1, max = 50), nested)]
    pub lines: Vec<NewLine>,
}

#[derive(Debug, Problem)]
pub enum OrderError {
    #[problem(
        status = 409,
        code = "not_confirmed",
        detail = "Only a confirmed order can be cancelled."
    )]
    NotConfirmed,
    #[problem(transparent)]
    Data(DataError),
}

impl From<DataError> for OrderError {
    fn from(error: DataError) -> Self {
        Self::Data(error)
    }
}

#[service]
pub struct OrderService {
    orders: Arc<dyn Orders>,
    lines: Arc<dyn Lines>,
    catalog: Arc<dyn Catalog>,
}

impl OrderService {
    pub async fn place(&self, new: NewOrder) -> Result<Order, OrderError> {
        let order = self.save(new).await?;
        Ok(self.go_on(order).await?)
    }

    #[transactional]
    async fn save(&self, new: NewOrder) -> Result<Order, DataError> {
        let order = Order {
            id: uuid::Uuid::new_v4().to_string(),
            customer: new.customer,
            status: Status::Pending,
            total_cents: None,
            created_at: DateTime::default(),
        };
        let order = self.orders.insert(order).await?;
        for line in new.lines {
            let line = Line {
                id: 0,
                order_id: order.id.clone(),
                product_id: line.product_id,
                quantity: line.quantity,
            };
            self.lines.insert(line).await?;
        }
        Ok(order)
    }

    pub async fn cancel(&self, id: &str) -> Result<Order, OrderError> {
        self.orders.begin_cancel(id).await?;
        let order = self.orders.get(&id.to_owned()).await?;
        match order.status {
            Status::Cancelling | Status::Cancelled => Ok(self.go_on(order).await?),
            _ => Err(OrderError::NotConfirmed),
        }
    }

    /// Takes the next step, if there is one. It calls another service, so it is
    /// not in a transaction: that would keep the database busy while it waits.
    async fn go_on(&self, order: Order) -> Result<Order, DataError> {
        match order.status {
            Status::Pending => {
                let lines = self.lines.of(&order.id).await?;
                let lines = lines
                    .iter()
                    .map(|line| Item {
                        product_id: line.product_id,
                        quantity: line.quantity,
                    })
                    .collect();
                let answer = self.catalog.reserve(&order.id, Json(Wanted { lines }));
                let (status, total) = match answer.await {
                    Ok(reserved) => (Status::Confirmed, Some(reserved.total_cents)),
                    Err(error) if is_final(&error) => {
                        info!(order = order.id, %error, "the catalog refused");
                        (Status::Rejected, None)
                    }
                    Err(error) => {
                        warn!(order = order.id, %error, "the order has to wait");
                        return Ok(order);
                    }
                };
                self.orders.answer(&order.id, status, total).await?;
            }
            Status::Cancelling => {
                if let Err(error) = self.catalog.release(&order.id).await {
                    warn!(order = order.id, %error, "the products have to wait");
                    return Ok(order);
                }
                self.orders.cancelled(&order.id).await?;
            }
            Status::Confirmed | Status::Rejected | Status::Cancelled => return Ok(order),
        }
        self.orders.get(&order.id).await
    }
}

/// Asks again for the orders whose answer was lost.
#[scheduled(every = "10s", lock)]
async fn finish_orders(
    service: Arc<OrderService>,
    orders: Arc<dyn Orders>,
) -> Result<(), DataError> {
    for order in orders.unfinished().await? {
        let id = order.id.clone();
        let order = service.go_on(order).await?;
        info!(order = id, status = ?order.status, "asked the catalog again");
    }
    Ok(())
}

#[controller("/orders", authenticated)]
pub struct OrderController {
    service: Arc<OrderService>,
    orders: Arc<dyn Orders>,
}

#[routes]
impl OrderController {
    /// Places an order.
    ///
    /// The status says how it went. An order that is `pending` was accepted, and
    /// is confirmed or rejected when the catalog can be reached.
    #[post("/")]
    async fn place(&self, Valid(new): Valid<Json<NewOrder>>) -> Result<Created<Order>, OrderError> {
        let order = self.service.place(new).await?;
        let location = format!("/orders/{}", order.id);
        Ok(Created::new(order).at(location))
    }

    #[get("/{id}")]
    async fn find(&self, Path(id): Path<String>) -> Result<Json<Order>> {
        Ok(Json(self.orders.get(&id).await?))
    }

    /// `?status=pending&sort=-created_at` works too.
    #[get("/")]
    async fn list(&self, search: Search<Order>) -> Result<Json<Slice<Order>>> {
        Ok(Json(self.orders.search(&search).await?))
    }

    /// Cancels an order and puts the products back.
    #[post("/{id}/cancel")]
    async fn cancel(&self, Path(id): Path<String>) -> Result<Json<Order>, OrderError> {
        Ok(Json(self.service.cancel(&id).await?))
    }
}
