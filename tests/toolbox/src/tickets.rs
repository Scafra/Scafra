//! GraphQL with components in the resolvers.

use std::sync::atomic::{AtomicI64, Ordering};

use async_graphql::{ComplexObject, Object, Schema, SimpleObject, Subscription};
use scafra::prelude::*;
use scafra_graphql::{Answer, GraphQl, HasRole, Live, SignedIn};
use tokio_stream::{Stream, StreamExt};

#[service]
pub struct Counter {
    #[state]
    sold: AtomicI64,
}

#[derive(Debug, Problem)]
pub enum TicketError {
    #[problem(status = 409, code = "sold_out", detail = "There are no more tickets.")]
    SoldOut,
}

/// A place in the room.
#[derive(Debug, Clone, SimpleObject)]
#[graphql(complex)]
pub struct Ticket {
    number: i64,
}

#[ComplexObject]
impl Ticket {
    /// The one that was sold before.
    async fn before(&self) -> Option<Ticket> {
        (self.number > 1).then(|| Ticket {
            number: self.number - 1,
        })
    }
}

#[service]
pub struct Queries {
    counter: Arc<Counter>,
}

#[Object]
impl Queries {
    /// The last ticket.
    async fn last(&self) -> Option<Ticket> {
        let number = self.counter.sold.load(Ordering::SeqCst);
        (number > 0).then_some(Ticket { number })
    }

    #[graphql(guard = "SignedIn")]
    async fn me(&self) -> Option<String> {
        CurrentUser::current().and_then(|user| user.name().map(str::to_owned))
    }

    #[graphql(guard = "HasRole(\"owner\")")]
    async fn income(&self) -> i64 {
        self.counter.sold.load(Ordering::SeqCst) * 100
    }

    async fn careless(&self) -> async_graphql::Result<i64> {
        Ok("secret-value"
            .parse::<i64>()
            .map_err(|_| std::io::Error::other("secret-value"))?)
    }

    async fn careful(&self) -> async_graphql::Result<i64> {
        Err("come back tomorrow".into())
    }
}

#[service]
pub struct Changes {
    counter: Arc<Counter>,
}

#[Object]
impl Changes {
    async fn buy(&self, #[graphql(validator(minimum = 1))] amount: i64) -> Answer<Ticket> {
        if amount > 10 {
            return Err(TicketError::SoldOut.into());
        }
        let sold = self.counter.sold.fetch_add(amount, Ordering::SeqCst);
        Ok(Ticket {
            number: sold + amount,
        })
    }
}

#[service]
pub struct News {
    counter: Arc<Counter>,
}

#[Subscription]
impl News {
    /// Counts down from what was sold.
    async fn countdown(&self) -> impl Stream<Item = i64> {
        let sold = self.counter.sold.load(Ordering::SeqCst);
        tokio_stream::iter((0..sold).rev())
    }

    #[graphql(guard = "SignedIn")]
    async fn whose(&self) -> impl Stream<Item = Option<String>> {
        tokio_stream::iter([()]).map(|()| {
            let user = CurrentUser::current()?;
            user.name().map(str::to_owned)
        })
    }
}

#[provides]
pub fn graphql(queries: Arc<Queries>, changes: Arc<Changes>, news: Arc<News>) -> GraphQl {
    GraphQl::new(Schema::build(queries, changes, Live(news)))
}

/// For programs that are made from the schema.
#[get("/schema.graphql")]
async fn schema(graphql: Arc<GraphQl>) -> String {
    graphql.sdl().to_owned()
}

#[cfg(test)]
mod tests {
    use scafra::test::{TestApp, TestResponse};
    use serde_json::{json, Value};

    async fn ask(app: &TestApp, query: &str) -> Value {
        let answer = app.post("/graphql").json(&json!({ "query": query })).await;
        answer.assert_status(200).json()
    }

    #[scafra::test]
    async fn resolvers_use_components(app: TestApp) {
        let app = app.as_user("ada");
        assert_eq!(
            ask(&app, "{ last { number } }").await,
            json!({"data": {"last": null}})
        );
        let bought = ask(
            &app,
            "mutation { buy(amount: 2) { number before { number } } }",
        )
        .await;
        assert_eq!(
            bought["data"]["buy"],
            json!({"number": 2, "before": {"number": 1}})
        );
        assert_eq!(ask(&app, "{ me }").await["data"]["me"], "ada");
        let schema = app.get("/schema.graphql").await.text();
        assert!(schema.contains("type Ticket"), "{schema}");
    }

    #[scafra::test]
    async fn errors_say_what_a_client_may_know(app: TestApp) {
        let app = app.as_user("ada");
        let error = |answer: Value| answer["errors"][0].clone();
        let sold_out = error(ask(&app, "mutation { buy(amount: 11) { number } }").await);
        assert_eq!(sold_out["message"], "There are no more tickets.");
        assert_eq!(
            sold_out["extensions"],
            json!({"code": "sold_out", "status": 409})
        );
        let careless = error(ask(&app, "{ careless }").await);
        assert_eq!(careless["message"], "Internal Server Error");
        assert_eq!(careless["extensions"]["code"], "internal_error");
        let careful = error(ask(&app, "{ careful }").await);
        assert_eq!(careful["message"], "come back tomorrow");
        let invalid = error(ask(&app, "mutation { buy(amount: 0) { number } }").await);
        assert!(invalid["message"]
            .as_str()
            .unwrap()
            .contains("greater than"));
        let income = error(ask(&app, "{ income }").await);
        assert_eq!(
            income["extensions"],
            json!({"code": "forbidden", "status": 403})
        );
        let owner = app.as_user("eve").with_roles(["owner"]);
        assert_eq!(ask(&owner, "{ income }").await["data"]["income"], 0);
    }

    fn deep(levels: usize) -> String {
        let (open, close) = ("before { ".repeat(levels), " }".repeat(levels));
        format!("{{ last {{ {open} number {close} }} }}")
    }

    #[scafra::test]
    async fn large_queries_are_refused(app: TestApp) {
        let app = app.as_user("ada");
        assert!(ask(&app, &deep(12)).await["errors"].is_null());
        assert!(!ask(&app, &deep(20)).await["errors"].is_null());
        assert!(!ask(&app, &deep(10_000)).await["errors"].is_null());
        let wide = (0..600).map(|n| format!("a{n}: last {{ number }} "));
        let wide = format!("{{ {} }}", wide.collect::<String>());
        assert!(!ask(&app, &wide).await["errors"].is_null());
        assert!(!ask(&app, "{ __schema { types { name } } }").await["data"].is_null());
    }

    #[scafra::test(config("graphql.introspection" = false))]
    async fn the_schema_can_be_hidden(app: TestApp) {
        let app = app.as_user("ada");
        let answer = ask(&app, "{ __schema { types { name } } }").await;
        assert!(answer["data"]["__schema"].is_null(), "{answer}");
        let mistake = ask(&app, "{ lastt { number } }").await.to_string();
        assert!(!mistake.contains("Did you mean"), "{mistake}");
    }

    #[scafra::test]
    async fn a_new_client_gets_a_status(app: TestApp) {
        let app = app.as_user("ada");
        let send = |query: &str| {
            app.post("/graphql")
                .header("accept", "application/graphql-response+json")
                .json(&json!({ "query": query }))
        };
        let check = |answer: TestResponse, status: u16| {
            let answer = answer.assert_status(status);
            let kind = answer.header("content-type");
            assert_eq!(kind, Some("application/graphql-response+json"));
        };
        check(send("{ last { number } }").await, 200);
        check(send("{ nothing }").await, 400);
    }

    #[scafra::test]
    async fn only_json_from_a_user_is_read(app: TestApp) {
        let query = r#"{"query":"{ last { number } }"}"#;
        app.post("/graphql")
            .json(&json!({"query": "{ me }"}))
            .await
            .assert_status(401);
        app.get("/graphql").await.assert_status(401);
        let app = app.as_user("ada");
        // A form of another site can send this without asking first.
        let plain = app.post("/graphql").header("content-type", "text/plain");
        plain.body(query).await.assert_status(415);
        assert!(app
            .get("/graphql")
            .await
            .text()
            .contains("<h1>GraphQL</h1>"));
    }

    #[scafra::test]
    async fn a_subscription_is_a_stream_of_events(app: TestApp) {
        let app = app.as_user("ada");
        ask(&app, "mutation { buy(amount: 2) { number } }").await;
        let follow = |query: &str| {
            app.post("/graphql")
                .header("accept", "text/event-stream")
                .json(&json!({ "query": query }))
        };
        assert_eq!(
            follow("subscription { countdown }").await.text(),
            "event: next\ndata: {\"data\":{\"countdown\":1}}\n\n\
             event: next\ndata: {\"data\":{\"countdown\":0}}\n\n\
             event: complete\ndata: {}\n\n"
        );
        let whose = follow("subscription { whose }").await.text();
        assert!(whose.contains(r#"{"whose":"ada"}"#), "{whose}");
    }

    #[scafra::test(server)]
    async fn a_subscription_uses_a_socket(app: TestApp) {
        let app = app.as_user("ada");
        let header = [("sec-websocket-protocol", "graphql-transport-ws")];
        let mut socket = app.socket_with("/graphql/live", &header).await.unwrap();
        socket.send_text(r#"{"type":"connection_init"}"#).await;
        let mut next = async |wanted: &str| {
            let said = socket.receive_json::<Value>().await.unwrap();
            assert_eq!(said["type"], wanted, "{said}");
            said
        };
        next("connection_ack").await;
        for query in ["subscription { whose }", "subscription { nothing }"] {
            let ask = json!({"id": "1", "type": "subscribe", "payload": {"query": query}});
            socket.send_text(&ask.to_string()).await;
            let mut kinds = Vec::new();
            loop {
                let said = socket.receive_json::<Value>().await.unwrap();
                let kind = said["type"].as_str().unwrap().to_owned();
                if kind == "next" && query.contains("whose") {
                    assert_eq!(said["payload"]["data"]["whose"], "ada");
                }
                let is_last = kind == "complete" || kind == "error";
                kinds.push(kind);
                if is_last {
                    break;
                }
            }
            assert!(kinds.len() <= 2, "{kinds:?}");
        }
    }
}
