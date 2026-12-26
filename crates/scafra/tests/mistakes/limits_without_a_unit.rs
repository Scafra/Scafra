use scafra::prelude::*;

#[get("/orders")]
#[limits(timeout = 5)]
async fn orders() -> &'static str {
    "orders"
}

fn main() {}
