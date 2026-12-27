use scafra::prelude::*;

#[derive(Entity)]
#[entity(table = "products")]
struct Product {
    name: String,
}

fn main() {}
