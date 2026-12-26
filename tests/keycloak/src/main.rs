use scafra::prelude::*;

#[scafra::main]
async fn main() {}

#[get("/orders")]
#[roles("clerk")]
async fn orders(user: CurrentUser) -> String {
    format!("orders for {}", user.name().unwrap_or_default())
}

#[cfg(test)]
mod dishonest;
#[cfg(test)]
mod tests;
