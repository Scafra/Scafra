use scafra::prelude::*;
use serde::Serialize;

#[derive(Serialize, Schema)]
pub struct Price {
    cents: u32,
}

#[service]
pub struct Shop;

impl Shop {
    async fn next_price(&self) -> Price {
        Price { cents: 100 }
    }
}

// [live]
#[get("/chat")]
#[authenticated]
async fn chat(socket: Socket, user: CurrentUser) -> Response {
    let name = user.name().unwrap_or("somebody").to_owned();
    socket.open(move |mut connection| async move {
        while let Some(text) = connection.receive_text().await {
            connection.send_text(format!("{name}: {text}")).await?;
        }
        Ok(())
    })
}

#[get("/prices")]
#[public]
async fn prices(live: LiveEvents<Price>, shop: Arc<Shop>) -> Response {
    live.run(|sender| async move {
        loop {
            sender.send_json("price", &shop.next_price().await).await?;
        }
    })
}
// [/live]

// [limits]
#[post("/sign-in")]
#[public]
#[limits(rate = "5/1m")] // for each address
async fn sign_in() {}

#[get("/export")]
#[limits(rate = "100/1h", by = user)] // for each user, or a function of your own
async fn export() {}
// [/limits]
