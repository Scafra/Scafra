use scafra::prelude::*;

#[get("/reports")]
#[roles("admin")]
async fn reports() -> &'static str {
    "reports"
}

#[controller("/orders")]
struct Orders;

#[routes]
impl Orders {
    #[get("/")]
    #[authenticated]
    async fn list(&self) -> &'static str {
        "orders"
    }
}

// Starts without `security`, since no route needs a logged-in user, so it
// must not stop the build.
#[controller("/status", authenticated)]
struct Status;

#[routes]
impl Status {
    #[get("/")]
    #[public]
    async fn show(&self) -> &'static str {
        "up"
    }
}

#[scafra::main]
async fn main() {}
