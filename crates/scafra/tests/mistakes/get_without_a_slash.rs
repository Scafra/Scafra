use scafra::prelude::*;

#[get("orders")]
async fn orders() -> &'static str {
    "orders"
}

fn main() {}
