use scafra::prelude::*;

#[get("/hello")]
async fn hello() -> &'static str {
    "Hello from Scafra"
}

#[scafra::main]
async fn main() {}
