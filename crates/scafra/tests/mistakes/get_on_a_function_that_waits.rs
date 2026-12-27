use scafra::prelude::*;

#[get("/orders")]
fn orders() -> &'static str {
    "orders"
}

fn main() {}
