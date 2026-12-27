use scafra::prelude::*;

#[roles("admin")]
#[get("/reports")]
async fn reports() -> &'static str {
    "reports"
}

#[controller("/orders", authenticated)]
pub struct Orders;

#[routes]
impl Orders {
    #[get("/")]
    async fn list(&self) -> &'static str {
        "orders"
    }
}

#[scafra::main]
async fn main() {}
