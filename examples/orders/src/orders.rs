use scafra::prelude::*;
use serde::{Deserialize, Serialize};

use crate::notifications::Notifier;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Entity, Schema)]
#[entity(table = "orders")]
#[serde(rename_all = "camelCase")]
pub struct Order {
    #[id]
    pub id: i64,
    pub customer: String,
    pub status: String,
    pub total_cents: i64,
}

#[repository]
pub trait Orders: Crud<Order, i64> {
    #[query("select * from orders where customer = :customer order by id")]
    async fn by_customer(&self, customer: &str, page: Page) -> Result<Slice<Order>, DataError>;

    #[query("insert into order_events (order_id, kind) values (:order_id, :kind)")]
    async fn record(&self, order_id: i64, kind: &str) -> Result<(), DataError>;
}

/// A new order.
#[derive(Debug, Clone, Serialize, Deserialize, Validate, Schema)]
#[serde(rename_all = "camelCase")]
pub struct PlaceOrder {
    /// The email address of the customer.
    #[validate(email)]
    pub customer: String,
    #[validate(range(min = 1, max = 10_000_000))]
    pub total_cents: i64,
}

#[derive(Debug, Problem)]
pub enum OrderError {
    #[problem(status = 409, code = "order_closed", detail = "The order is closed.")]
    Closed,
    #[problem(from)]
    Data(DataError),
}

#[service]
pub struct OrderService {
    orders: Arc<dyn Orders>,
    notifier: Arc<dyn Notifier>,
}

impl OrderService {
    /// The order and its event are saved together, or not at all.
    #[transactional]
    pub async fn place(&self, order: PlaceOrder) -> Result<Order, OrderError> {
        let order = self
            .orders
            .insert(Order {
                id: 0,
                customer: order.customer,
                status: "open".to_owned(),
                total_cents: order.total_cents,
            })
            .await?;
        self.orders.record(order.id, "placed").await?;
        self.notifier.order_placed(&order.customer, order.id);
        Ok(order)
    }

    #[transactional]
    pub async fn close(&self, id: i64) -> Result<Order, OrderError> {
        let mut order = self.orders.get(&id).await?;
        if order.status == "closed" {
            return Err(OrderError::Closed);
        }
        order.status = "closed".to_owned();
        self.orders.record(id, "closed").await?;
        Ok(self.orders.update(&order).await?)
    }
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
    /// The customer gets a confirmation.
    #[post("/")]
    async fn place(
        &self,
        Valid(order): Valid<Json<PlaceOrder>>,
    ) -> Result<Created<Order>, OrderError> {
        let order = self.service.place(order).await?;
        let location = format!("/orders/{}", order.id);
        Ok(Created::new(order).at(location))
    }

    /// Finds one order.
    #[get("/{id}")]
    async fn find(&self, Path(id): Path<i64>) -> Result<Json<Order>> {
        Ok(Json(self.orders.get(&id).await?))
    }

    #[get("/")]
    async fn list(&self, Query(page): Query<Page>) -> Result<Json<Slice<Order>>> {
        Ok(Json(self.orders.list(page).await?))
    }
}

/// Closes an order. Only clerks may do it.
#[roles("clerk")]
#[post("/orders/{id}/close")]
async fn close(service: Arc<OrderService>, Path(id): Path<i64>) -> Result<Json<Order>, OrderError> {
    Ok(Json(service.close(id).await?))
}

#[get("/customers/{customer}/orders")]
async fn of_customer(
    orders: Arc<dyn Orders>,
    Path(customer): Path<String>,
    Query(page): Query<Page>,
) -> Result<Json<Slice<Order>>> {
    Ok(Json(orders.by_customer(&customer, page).await?))
}
