//! Live messages from another instance.

use std::sync::Arc;

use scafra::prelude::*;
use scafra_channels::Channels;
use scafra_redis::{channels::SharedChannels, Redis};

/// Sends as an instance that nobody is connected to.
#[post("/other-instance")]
#[public]
async fn from_another(#[inject] redis: Redis, ours: Arc<SharedChannels>) -> Result<()> {
    let other = Channels::new();
    let _relay = SharedChannels::connect(redis, &other, ours.topic());
    Ok(other
        .send_to(&CurrentUser::new("ada"), "hello", &"from the other")
        .await?)
}

#[post("/this-instance")]
#[public]
async fn from_this(channels: Channels) -> Result<()> {
    Ok(channels
        .send_to(&CurrentUser::new("ada"), "hello", &"from this")
        .await?)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use scafra::test::TestApp;
    use serde_json::Value;

    #[scafra::test(server)]
    async fn messages_reach_the_clients_of_every_instance(app: TestApp) {
        let mut socket = app
            .as_user("ada")
            .socket("/channels?follow=me")
            .await
            .unwrap();
        let path = "/other-instance";
        // The first ones can be sent before this instance listens.
        let first = loop {
            app.post(path).await.assert_status(200);
            let next = socket.receive_json::<Value>();
            if let Ok(first) = tokio::time::timeout(Duration::from_millis(200), next).await {
                break first.unwrap();
            }
        };
        assert_eq!(first["data"], "from the other");
        assert_eq!(first["channel"], "me");
        // A message of this instance comes once, although Redis has it too.
        app.post("/this-instance").await.assert_status(200);
        app.post("/this-instance").await.assert_status(200);
        app.post(path).await.assert_status(200);
        let mut own = 0;
        loop {
            let next = socket.receive_json::<Value>().await.unwrap();
            if next["data"] == "from this" {
                own += 1;
            } else if own > 0 {
                break;
            }
        }
        assert_eq!(own, 2);
    }
}
