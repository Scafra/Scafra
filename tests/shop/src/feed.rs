//! Live events in the description of the API.

use scafra::prelude::*;
use serde::Serialize;

#[derive(Serialize, Schema)]
pub struct Changed {
    product: i64,
    price: i64,
}

/// The prices from now on.
#[get("/feed/prices")]
#[public]
async fn prices(live: LiveEvents<Changed>) -> Response {
    live.run(|sender| async move {
        let changed = Changed {
            product: 7,
            price: 25,
        };
        sender.send_json("price", &changed).await
    })
}

#[get("/feed/all")]
#[public]
async fn all(live: LiveEvents) -> Response {
    live.run(|sender| async move { sender.send_json("begin", &true).await })
}

#[cfg(test)]
mod tests {
    use scafra::test::TestApp;
    use serde_json::{json, Value};

    async fn answers(app: &TestApp) -> (Value, [Value; 2]) {
        let document: Value = app.get("/openapi.json").await.json();
        let of = |path: &str| {
            document["paths"][path]["get"]["responses"]["200"]["content"]["text/event-stream"]
                .clone()
        };
        let found = [of("/feed/prices"), of("/feed/all")];
        (document["openapi"].clone(), found)
    }

    #[scafra::test(config("openapi.spec" = 3.2))]
    async fn events_are_described(app: TestApp) {
        let sent = app.get("/feed/prices").await.assert_status(200).text();
        assert_eq!(sent, "event: price\ndata: {\"product\":7,\"price\":25}\n\n");
        let (version, [prices, all]) = answers(&app).await;
        assert_eq!(version, "3.2.0");
        assert_eq!(
            prices["itemSchema"]["properties"]["data"],
            json!({
                "type": "string",
                "contentMediaType": "application/json",
                "contentSchema": {"$ref": "#/components/schemas/Changed"},
            })
        );
        assert_eq!(
            all["itemSchema"]["properties"]["data"],
            json!({"type": "string"})
        );
    }

    #[scafra::test]
    async fn older_programs_see_a_stream_of_text(app: TestApp) {
        let (version, found) = answers(&app).await;
        assert_eq!(version, "3.1.0");
        assert_eq!(
            found,
            [(); 2].map(|()| json!({"schema": {"type": "string"}}))
        );
    }
}
