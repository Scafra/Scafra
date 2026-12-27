use scafra::prelude::*;
use serde::{Deserialize, Serialize};

use crate::data::Orders;

// [errors]
#[derive(Serialize, Deserialize, Validate, Schema)]
pub struct PlaceOrder {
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
// [/errors]

#[derive(Debug, Serialize, Schema)]
pub struct Order {
    pub id: i64,
    pub total_cents: i64,
}

#[service]
pub struct OrderService {
    orders: Arc<dyn Orders>,
}

impl OrderService {
    async fn place(&self, order: PlaceOrder) -> Result<Order, OrderError> {
        if order.total_cents == 13 {
            return Err(OrderError::Closed);
        }
        let row = crate::data::Order {
            id: 0,
            customer: order.customer,
        };
        let id = self.orders.insert(row).await?.id;
        Ok(Order {
            id,
            total_cents: order.total_cents,
        })
    }
}

// The route on its own, with the row of the database.
pub mod found {
    use scafra::prelude::*;

    use crate::data::{Order, Orders};

    // [route]
    #[get("/orders/{id}")]
    async fn find(orders: Arc<dyn Orders>, Path(id): Path<i64>) -> Result<Json<Order>> {
        Ok(Json(orders.get(&id).await?))
    }
    // [/route]
}

// [controller]
#[controller("/orders", authenticated)]
pub struct OrderController {
    service: Arc<OrderService>,
}

#[routes]
impl OrderController {
    /// Places an order.
    #[post("/")]
    async fn place(
        &self,
        Valid(order): Valid<Json<PlaceOrder>>,
    ) -> Result<Created<Order>, OrderError> {
        Ok(Created::new(self.service.place(order).await?))
    }
}
// [/controller]
