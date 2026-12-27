use scafra::prelude::*;

#[get("/orders")]
#[public]
#[roles("admin")]
async fn orders() -> &'static str {
    "orders"
}

fn main() {}
