use scafra::prelude::*;

#[get("/orders")]
#[roles]
async fn orders() -> &'static str {
    "orders"
}

fn main() {}
