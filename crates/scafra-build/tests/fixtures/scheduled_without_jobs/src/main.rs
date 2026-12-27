use scafra::prelude::*;

#[scheduled(every = "1h")]
async fn clean_up() {}

#[scafra::main]
async fn main() {}
