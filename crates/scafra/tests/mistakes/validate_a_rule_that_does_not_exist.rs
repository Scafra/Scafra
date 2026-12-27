use scafra::prelude::*;

#[derive(Validate)]
struct Customer {
    #[validate(mail)]
    mail: String,
}

fn main() {}
