use scafra::prelude::*;
use scafra::web::axum::Json;

struct Order {
    id: u64,
}

#[get("/orders")]
async fn order() -> Json<Order> {
    Json(Order { id: 1 })
}

#[controller("/lines")]
struct Lines;

#[routes]
impl Lines {
    #[get("/")]
    async fn order(&self) -> Result<Json<Order>, Problem> {
        Ok(Json(Order { id: 2 }))
    }
}

fn main() {
    let _ = Order { id: 0 }.id;
}
