use scafra::prelude::*;
use scafra_messaging::{Message, Messages};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Id)]
pub struct OrderId(pub i64);

#[derive(Debug, Clone, Entity, Serialize, Deserialize)]
#[entity(table = "orders")]
pub struct Order {
    #[id]
    pub id: OrderId,
    pub item: String,
    pub amount: i64,
}

#[repository]
pub trait Orders: Crud<Order, OrderId> {}

/// Somebody ordered something.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Message, Schema)]
#[message("orders.placed", key = item)]
pub struct OrderPlaced {
    pub id: OrderId,
    pub item: String,
    pub amount: i64,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct NewOrder {
    pub item: String,
    pub amount: i64,
}

#[service]
pub struct Shop {
    orders: Arc<dyn Orders>,
    messages: Messages,
}

impl Shop {
    #[transactional]
    pub async fn place(&self, order: NewOrder) -> Result<Order, DataError> {
        let NewOrder { item, amount } = order;
        let id = OrderId(0);
        let order = self.orders.insert(Order { id, item, amount }).await?;
        self.messages
            .send(&OrderPlaced {
                id: order.id,
                item: order.item.clone(),
                amount: order.amount,
            })
            .await?;
        if amount < 0 {
            return Err(DataError::Other("the order is undone".into()));
        }
        Ok(order)
    }
}

#[post("/orders")]
async fn place(shop: Arc<Shop>, order: Json<NewOrder>) -> Result<Json<Order>> {
    Ok(Json(shop.place(order.0).await?))
}
