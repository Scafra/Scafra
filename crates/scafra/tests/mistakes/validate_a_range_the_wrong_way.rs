use scafra::prelude::*;

#[derive(Validate)]
struct Order {
    #[validate(range(min = 5, max = 1))]
    count: u32,
}

fn main() {}
