use scafra::prelude::*;
use scafra_mcp::tool;
use serde::Deserialize;

use crate::data::{Order, Orders};

#[derive(Deserialize, Validate, Schema)]
pub struct OrderNumber {
    pub number: i64,
}

// [tool]
/// Finds an order by its number.
#[tool(read_only)]
async fn find_order(input: &OrderNumber, orders: Arc<dyn Orders>) -> Result<Json<Order>> {
    Ok(Json(orders.get(&input.number).await?))
}
// [/tool]
