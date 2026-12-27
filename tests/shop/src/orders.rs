use scafra::{
    data::chrono::{DateTime, Utc},
    prelude::*,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Id)]
pub struct OrderId(pub i64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, DbEnum, Schema)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Open,
    Paid,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Entity, Schema)]
#[entity(table = "orders")]
#[serde(rename_all = "camelCase")]
pub struct Order {
    #[id]
    #[search]
    pub id: OrderId,
    #[search]
    pub customer: String,
    #[search]
    pub status: Status,
    #[search]
    pub total: i64,
    #[version]
    pub version: i64,
    #[created_at]
    #[search]
    pub created_at: DateTime<Utc>,
    #[updated_at]
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Entity, Schema)]
#[entity(table = "order_lines")]
pub struct Line {
    #[id]
    pub id: i64,
    #[belongs_to(Order)]
    pub order_id: OrderId,
    pub product: String,
}

impl Factory for Order {
    fn make(number: u32) -> Self {
        Self {
            id: OrderId(0),
            customer: format!("customer {number}"),
            status: Status::Open,
            total: i64::from(number) * 100,
            version: 1,
            created_at: DateTime::default(),
            updated_at: DateTime::default(),
        }
    }
}

#[repository]
pub trait Orders: Crud<Order, OrderId> {
    #[query("insert into reservations (order_id, product) values (:order, :product)")]
    async fn reserve(&self, order: OrderId, product: &str) -> Result<(), DataError>;

    #[query("select count(*) from reservations")]
    async fn reservations(&self) -> Result<i64, DataError>;
}

#[repository]
pub trait Lines: Crud<Line, i64> + ChildrenOf<Order, Line> {}

#[derive(Debug, Deserialize, Serialize, Validate, Schema)]
pub struct NewOrder {
    #[validate(length(min = 1, max = 50))]
    pub customer: String,
    #[validate(range(min = 1))]
    pub total: i64,
    #[validate(length(max = 10))]
    pub products: Vec<String>,
}

/// Something happened that others can react to.
pub struct OrderPlaced {
    pub order: Order,
    pub products: Vec<String>,
}

#[service]
pub struct OrderService {
    orders: Arc<dyn Orders>,
    lines: Arc<dyn Lines>,
    events: Events,
}

impl OrderService {
    #[transactional]
    pub async fn place(&self, new: NewOrder) -> Result<Order, DataError> {
        let order = Order {
            customer: new.customer,
            total: new.total,
            ..Order::make(0)
        };
        let order = self.orders.insert(order).await?;
        for product in &new.products {
            let line = Line {
                id: 0,
                order_id: order.id,
                product: product.clone(),
            };
            self.lines.insert(line).await?;
        }
        let products = new.products;
        let placed = OrderPlaced {
            order: order.clone(),
            products,
        };
        self.events.publish(placed).await?;
        Ok(order)
    }
}

/// Part of the transaction: nothing is sold that cannot be reserved.
#[on_event]
async fn reserve(event: &OrderPlaced, orders: Arc<dyn Orders>) -> Result<(), DataError> {
    for product in &event.products {
        orders.reserve(event.order.id, product).await?;
        if product == "sold out" {
            return Err(DataError::NotFound);
        }
    }
    Ok(())
}

#[derive(Serialize, Schema)]
struct OrderWithLines {
    #[serde(flatten)]
    order: Order,
    lines: Vec<Line>,
}

/// Orders with their lines, a page at a time.
#[get("/orders")]
async fn list(
    search: Search<Order>,
    orders: Arc<dyn Orders>,
    lines: Arc<dyn Lines>,
) -> Result<Json<Slice<OrderWithLines>>> {
    let found = orders.search(&search).await?;
    let mut lines = lines.children_of(&found.items).await?;
    Ok(Json(found.map(|order| OrderWithLines {
        lines: lines.take(&order.id),
        order,
    })))
}

#[post("/orders")]
async fn place(
    Valid(new): Valid<Json<NewOrder>>,
    service: Arc<OrderService>,
) -> Result<Created<Order>> {
    let order = service.place(new).await?;
    let location = format!("/orders/{}", order.id);
    Ok(Created::new(order).at(location))
}

/// Replaces an order. The version must be the one that was read.
#[put("/orders/{id}")]
async fn replace(
    Path(id): Path<OrderId>,
    orders: Arc<dyn Orders>,
    Json(order): Json<Order>,
) -> Result<Json<Order>> {
    Ok(Json(orders.update(&Order { id, ..order }).await?))
}

#[seed]
async fn example_orders(orders: Arc<dyn Orders>) -> Result<(), DataError> {
    orders.insert_all(Order::many(25)).await?;
    Ok(())
}
