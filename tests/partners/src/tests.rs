use std::time::Duration;

use scafra::{prelude::*, test::TestApp};
use scafra_cache::{CacheSettings, Caches, StoreKind};
use scafra_client::{FakeHttp, Reply};
use scafra_redis::{caches::RedisCaches, redis::AsyncCommands, Redis};
use serde_json::{json, Value};

use crate::payments::{NewPayment, Payment, Payments};

const KEY: &str = "a key for tests with enough characters";
const PEN: Payment = Payment { id: 7, amount: 250 };

#[scafra::test]
async fn arguments_and_answers_have_the_types_of_a_controller(app: TestApp) {
    let http = app.shared::<FakeHttp>();
    http.answer("payments", "GET /api/payments/7", Reply::json(&PEN));
    http.answer("payments", "GET /api/payments/8", Reply::status(404));
    http.answer(
        "payments",
        "GET /api/customers/*/payments",
        Reply::json(&[PEN]),
    );
    http.answer("payments", "POST /api/payments", Reply::json(&PEN));

    assert_eq!(app.get("/payments/7").await.json::<Payment>(), PEN);
    app.get("/payments/8").await.assert_status(404);
    app.get("/customers/a%2Fb%20c?text=x%26y")
        .await
        .assert_status(200);
    let new = NewPayment { amount: 250 };
    app.post("/payments").json(&new).await.assert_status(201);

    let sent = http.sent("payments");
    assert_eq!(sent.len(), 4);
    assert_eq!(sent[2].path, "/api/customers/a%2Fb%20c/payments");
    assert_eq!(sent[2].query.as_deref(), Some("text=x%26y"));
    assert_eq!(sent[3].json::<NewPayment>().amount, 250);
    for request in &sent {
        let token = request.header("authorization");
        assert_eq!(token, Some("Bearer the token of this application"));
    }
    // A value cannot lead to another path.
    app.get("/customers/..%2F..").await.assert_status(200);
    app.get("/customers/%2E%2E").await.assert_status(500);
    let all = http.sent("payments").len();
    assert_eq!(all, 5);
}

#[scafra::test]
async fn only_calls_that_can_be_repeated_are_tried_again(app: TestApp) {
    let http = app.shared::<FakeHttp>();
    http.answer("payments", "GET /api/payments/7", Reply::timeout());
    http.answer("payments", "GET /api/payments/7", Reply::status(503));
    http.answer("payments", "GET /api/payments/7", Reply::json(&PEN));
    app.get("/payments/7").await.assert_status(200);
    assert_eq!(http.sent("payments").len(), 3);

    // A payment is not made twice.
    http.answer("payments", "POST /api/payments", Reply::timeout());
    let new = NewPayment { amount: 250 };
    app.post("/payments").json(&new).await.assert_status(504);
    assert_eq!(http.sent("payments").len(), 4);

    // The method says that this one can be repeated.
    http.answer(
        "payments",
        "POST /api/v2/payments/7/check",
        Reply::unreachable(),
    );
    http.answer(
        "payments",
        "POST /api/v2/payments/7/check",
        Reply::status(204),
    );
    app.post("/payments/7/check").await.assert_status(204);
    assert_eq!(http.sent("payments").len(), 6);
}

#[scafra::test(config(
    "security.enabled" = true,
    "security.jwt.enabled" = true,
    "security.jwt.secret" = KEY,
))]
async fn an_open_circuit_is_seen_and_closes_again(app: TestApp) {
    let app = app.as_user("eve").with_roles(["operator"]);
    let http = app.shared::<FakeHttp>();
    let down = Reply::status(500);
    http.answer("payments", "GET /api/payments/7", down.clone());
    http.answer("payments", "GET /api/customers/ada/payments", down);
    app.get("/payments/7").await.assert_status(502);
    // The fourth failure opens the circuit in the middle of the attempts, and
    // the fallback answers.
    let payments: Vec<Payment> = app.get("/customers/ada").await.assert_status(200).json();
    assert_eq!(payments, []);
    assert_eq!(http.sent("payments").len(), 4);
    let refused = app.get("/payments/7").await.assert_status(503);
    assert_eq!(refused.json::<Value>()["code"], "service_unavailable");
    assert_eq!(http.sent("payments").len(), 4);

    let metrics = app.get("/metrics").await.text();
    for line in [
        "scafra_resilience_circuit{name=\"payments\"} 2",
        "scafra_resilience_calls_total{name=\"payments\",outcome=\"fallback\"} 1",
        "http_client_request_duration_seconds_count{client=\"payments\"",
    ] {
        assert!(metrics.contains(line), "{line}\n{metrics}");
    }
    let guards: Value = app
        .get("/actuator/resilience")
        .await
        .assert_status(200)
        .json();
    let payments = guards
        .as_array()
        .unwrap()
        .iter()
        .find(|guard| guard["name"] == "payments");
    assert_eq!(payments.unwrap()["circuit"], "open", "{guards}");

    app.advance(Duration::from_secs(31)).await;
    http.answer("payments", "GET /api/payments/9", Reply::json(&PEN));
    app.get("/payments/9").await.assert_status(200);
    let clients: Value = app.get("/actuator/clients").await.json();
    assert_eq!(clients[0]["circuit"], "closed", "{clients}");
}

#[scafra::test]
async fn a_call_without_a_reply_fails_the_test_with_its_name(app: TestApp) {
    app.get("/payments/7").await.assert_status(500);
    assert_eq!(app.shared::<FakeHttp>().sent("payments").len(), 1);
}

#[scafra::test(config(
    "security.enabled" = true,
    "security.jwt.enabled" = true,
    "security.jwt.secret" = KEY,
))]
async fn the_token_of_the_caller_is_only_sent_on_when_it_is_asked_for(app: TestApp) {
    let http = app.shared::<FakeHttp>();
    http.answer("profiles", "GET /me", Reply::json(&"ada"));
    http.answer("payments", "GET /api/payments/7", Reply::json(&PEN));
    // The user of a test has no token.
    app.as_user("ada").get("/me").await.assert_status(200);

    let claims = json!({"sub": "ada", "exp": 4_000_000_000_u64});
    let key = jsonwebtoken::EncodingKey::from_secret(KEY.as_bytes());
    let token = jsonwebtoken::encode(&jsonwebtoken::Header::default(), &claims, &key).unwrap();
    let bearer = format!("Bearer {token}");
    for path in ["/me", "/payments/7"] {
        let request = app.get(path).header("authorization", &bearer);
        request.await.assert_status(200);
    }
    let sent = http.sent("profiles");
    assert_eq!(sent[0].header("authorization"), None);
    assert_eq!(sent[1].header("authorization"), Some(bearer.as_str()));
    let own = http.sent("payments")[0].headers["authorization"].clone();
    assert_eq!(own, "Bearer the token of this application");
}

#[scafra::test]
async fn addresses_from_others_do_not_lead_into_the_network(app: TestApp) {
    let http = app.shared::<FakeHttp>();
    http.answer(
        "public_web",
        "GET https://example.com/hook",
        Reply::json(&"thanks"),
    );
    let ask = |url: &str| app.post("/hooks").json(&json!({"url": url}));
    ask("https://example.com/hook?a=1").await.assert_status(200);
    for inside in [
        "http://127.0.0.1:5432/",
        "http://169.254.169.254/latest/meta-data",
        "http://[::1]/",
        "http://2130706433/",
        "file:///etc/passwd",
    ] {
        ask(inside).await.assert_status(502);
    }
    assert_eq!(http.sent("public_web").len(), 1);
}

#[scafra::test]
async fn functions_without_http_are_protected_the_same_way(app: TestApp) {
    let price = |item: &'static str| {
        let app = app.clone();
        async move { app.get(&format!("/prices/{item}")).await.text() }
    };
    assert_eq!(price("12").await, "12");
    assert_eq!(price("pen").await, "3 after 3");
    // An error for good is neither tried again nor hidden.
    assert_eq!(price("paper").await, "there is no price");
    assert_eq!(price("ink").await, "1000 after 7");
    assert_eq!(price("chalk").await, "the file is locked");
    // Six failures in a row opened the circuit.
    app.get("/prices/pen").await.assert_status(503);
    app.advance(Duration::from_secs(31)).await;
    assert_eq!(price("ink").await, "1000 after 11");
}

struct Friendly;

#[scafra_client::__private::async_trait]
impl Payments for Friendly {
    async fn find(&self, id: u32) -> Result<Option<Json<Payment>>, scafra_client::ClientError> {
        Ok(Some(Json(Payment { id, amount: 1 })))
    }
    async fn of(
        &self,
        _: Path<String>,
        _: Query<crate::payments::Search>,
    ) -> Result<Json<Vec<Payment>>, scafra_client::ClientError> {
        Ok(Json(Vec::new()))
    }
    async fn create(
        &self,
        new: Json<NewPayment>,
    ) -> Result<Json<Payment>, scafra_client::ClientError> {
        Ok(Json(Payment {
            id: 1,
            amount: new.amount,
        }))
    }
    async fn check(&self, _: u32) -> Result<NoContent, scafra_client::ClientError> {
        Ok(NoContent)
    }
}

fn friendly() -> Arc<dyn Payments> {
    Arc::new(Friendly)
}

#[scafra::test(replace(friendly))]
async fn a_client_is_a_trait_that_a_test_can_replace(app: TestApp) {
    assert_eq!(app.get("/payments/3").await.json::<Payment>().id, 3);
}

async fn reads(app: &TestApp) -> u32 {
    app.get("/reads").await.json()
}

/// The same behavior wherever the values are.
async fn remembers(app: &TestApp) {
    let amount = |id: u32| async move {
        let price: Value = app.get(&format!("/catalog/{id}")).await.json();
        price["amount"].as_i64()
    };
    for _ in 0..3 {
        assert_eq!(amount(1).await, Some(100));
    }
    assert_eq!(reads(app).await, 1);
    // The answer that there is nothing is remembered too.
    for _ in 0..2 {
        app.get("/catalog/9").await.assert_status(404);
    }
    assert_eq!(reads(app).await, 2);

    // The transaction sees its own change, and the others see it afterwards.
    let change = app
        .put("/changes/false")
        .json(&json!({"id": 1, "amount": 150}));
    assert_eq!(change.await.assert_status(200).json::<i64>(), 150);
    assert_eq!(amount(1).await, Some(150));
    // A change that was undone is never seen.
    let change = app
        .put("/changes/true")
        .json(&json!({"id": 1, "amount": 999}));
    change.await.assert_status(500);
    assert_eq!(amount(1).await, Some(150));

    let label = app.get("/catalog/1/label").await.text();
    assert_eq!(app.get("/catalog/1/label").await.text(), label);
    assert_ne!(app.get("/catalog/2/label").await.text(), label);
}

#[scafra::test]
async fn results_are_remembered_in_the_process(app: TestApp) {
    remembers(&app).await;
    let metrics = app.get("/metrics").await.text();
    for line in [
        "scafra_cache_requests_total{cache=\"labels\",outcome=\"hit\"} 1",
        "scafra_cache_entries{cache=\"prices\"}",
    ] {
        assert!(metrics.contains(line), "{line}\n{metrics}");
    }
}

#[scafra::test(config("cache.store" = "redis"))]
async fn the_configuration_alone_moves_them_to_redis(app: TestApp) {
    remembers(&app).await;
    let metrics = app.get("/metrics").await.text();
    assert!(!metrics.contains("outcome=\"error\"} "), "{metrics}");
}

#[scafra::test(config("cache.store" = "layered"))]
async fn in_two_layers_the_memory_answers_before_redis(app: TestApp) {
    remembers(&app).await;
    let metrics = app.get("/metrics").await.text();
    assert!(!metrics.contains("outcome=\"error\"} "), "{metrics}");
    assert!(metrics.contains("scafra_cache_entries{cache=\"prices\"}"));
}

#[scafra::test]
async fn an_instance_hears_through_redis_what_another_removes(redis: Redis) {
    let settings = CacheSettings {
        store: StoreKind::Layered,
        ..CacheSettings::default()
    };
    let instance = || {
        let store = Arc::new(RedisCaches::new(redis.clone(), "two-instances"));
        Caches::new(settings.clone(), Some(store), &Arc::default()).unwrap()
    };
    let (one, two) = (instance(), instance());
    let (one, two) = (one.cache("prices"), two.cache("prices"));
    // Each empties its memory once it listens. A slow machine takes longer than
    // any fixed pause, so wait until Redis counts both, and then for the
    // emptying that follows right after.
    let mut server = redis.connection();
    loop {
        let counted: Vec<(String, i64)> = scafra_redis::redis::cmd("PUBSUB")
            .arg("NUMSUB")
            .arg("two-instances:caches")
            .query_async(&mut server)
            .await
            .unwrap();
        if counted
            .first()
            .is_some_and(|(_, listeners)| *listeners >= 2)
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    one.put("pen", 1).await;
    // `two` hears of the put, and forgets what it read while the news was on
    // the way. Only what it reads after that stays in its memory.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(two.get::<i32>("pen").await, Some(1));

    // Nobody hears of a change that is made behind the caches.
    let key = "two-instances:cache:prices:\"pen\"";
    server.set::<_, _, ()>(key, "5").await.unwrap();
    assert_eq!(two.get::<i32>("pen").await, Some(1));

    one.put("pen", 2).await;
    let hears = async {
        while two.get::<i32>("pen").await != Some(2) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        one.evict("pen").await;
        while two.get::<i32>("pen").await.is_some() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let heard = tokio::time::timeout(Duration::from_secs(5), hears).await;
    heard.expect("the other instance did not hear of it");
}

#[scafra::test(config("cache.store" = "redis", "redis.url" = "redis://127.0.0.1:1"))]
async fn without_redis_everything_works_and_the_errors_are_counted(app: TestApp) {
    for _ in 0..3 {
        app.get("/catalog/1").await.assert_status(200);
    }
    assert_eq!(reads(&app).await, 3);
    let metrics = app.get("/metrics").await.text();
    assert!(
        metrics.contains("cache=\"prices\",outcome=\"error\"}"),
        "{metrics}"
    );
}

#[scafra::test(config("security.enabled" = true, "security.jwt.enabled" = true, "security.jwt.secret" = KEY))]
async fn an_operator_sees_and_clears_a_cache(app: TestApp) {
    let app = app.as_user("eve").with_roles(["operator"]);
    for _ in 0..4 {
        app.get("/catalog/1").await.assert_status(200);
    }
    let caches: Value = app.get("/actuator/caches").await.assert_status(200).json();
    assert_eq!(caches[0]["hitPercent"], 75, "{caches}");
    assert_eq!(caches[0]["entries"], 1);
    let clear = app
        .post("/actuator/caches/clear")
        .json(&json!({"name": "prices"}));
    clear.await.assert_status(200);
    app.get("/catalog/1").await.assert_status(200);
    assert_eq!(reads(&app).await, 2);
}
