use std::collections::HashMap;

use greeting_kit::{Greeter, Punctuation};
use scafra::{core::Qualified, prelude::*, test::TestApp};
use serde_json::{json, Value};

use crate::components::Primary;

#[scafra::test]
async fn components_from_a_library_need_no_registration(app: TestApp) {
    let response = app.get("/greet/Ada").await.assert_status(200);
    assert_eq!(response.text(), "Good day, Ada!");
    assert_eq!(app.get("/addresses").await.text(), "primary replica");
    assert_eq!(app.get("/price/tea").await.json::<u32>(), 30);
}

struct Silent;
impl Greeter for Silent {
    fn greet(&self, _: &str) -> String {
        String::new()
    }
}
fn silent() -> Arc<dyn Greeter> {
    Arc::new(Silent)
}

#[scafra::test(
    replace(silent, HashMap::from([("tea".to_owned(), 1_u32)]), Qualified::<Primary, _>::new("other".to_owned())),
    config("security.enabled" = false)
)]
async fn every_provider_can_be_replaced(app: TestApp) {
    assert_eq!(app.get("/greet/Ada").await.text(), "");
    assert_eq!(app.get("/price/tea").await.json::<u32>(), 1);
    assert_eq!(app.get("/addresses").await.text(), "other replica");
}

#[scafra::test(replace(Punctuation("?".to_owned())))]
async fn a_default_from_a_library_can_be_replaced(app: TestApp) {
    assert_eq!(app.get("/greet/Ada").await.text(), "Good day, Ada?");
}

#[scafra::test]
async fn lifecycle_functions_run_in_order(app: TestApp) {
    let journal: Vec<String> = app.get("/journal").await.json();
    assert_eq!(journal, ["start 1", "start 2", "ready"]);
}

#[scafra::test]
async fn routes_are_closed_until_a_policy_opens_them(app: TestApp) {
    app.get("/private").await.assert_status(401);
    app.get("/raw").await.assert_status(401);
    app.get("/nowhere").await.assert_status(401);
    let ada = app.as_user("ada");
    assert_eq!(ada.get("/private").await.text(), "ada");
    assert_eq!(ada.get("/raw").await.text(), "3");
    ada.get("/nowhere").await.assert_status(404);
}

#[scafra::test]
async fn every_method_has_a_macro(app: TestApp) {
    assert_eq!(app.get("/marked").await.text(), "from the layer");
    assert_eq!(app.get("/methods").await.text(), "get from the layer");
    assert_eq!(app.post("/methods").body("abc").await.text(), "post 3");
    assert_eq!(app.put("/methods").body("abc").await.text(), "put abc");
    let form = app
        .patch("/methods")
        .header("content-type", "application/x-www-form-urlencoded")
        .body("a=1");
    assert_eq!(form.await.text(), "patch 1");
    app.delete("/methods").await.assert_status(204);
    let method = |name: &str| scafra::web::axum::http::Method::from_bytes(name.as_bytes()).unwrap();
    let head = app.request(method("HEAD"), "/methods/only").await;
    assert_eq!(head.header("x-head"), Some("yes"));
    let options = app.request(method("OPTIONS"), "/methods/only").await;
    assert_eq!(options.text(), "OPTIONS /methods/only /methods/only");
    app.get("/methods/only").await.assert_status(405);
    assert_eq!(app.get("/methods/query?a=b").await.text(), "0 a=b");
}

#[scafra::test]
async fn validation_lists_every_field_by_its_public_name(app: TestApp) {
    let response = app
        .post("/signup?limit=5")
        .json(&json!({
            "displayName": "a", "email": "nobody", "country": "dk", "age": null,
            "addresses": [{"street": "x"}, {"street": ""}], "role": "admin"
        }))
        .await
        .assert_status(400);
    let problem: Value = response.json();
    let fields = problem["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|error| {
            format!(
                "{} {}",
                error["field"].as_str().unwrap(),
                error["code"].as_str().unwrap()
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        fields,
        [
            "displayName length",
            "email email",
            "country pattern",
            "age required",
            "addresses[1].street length",
            "role custom"
        ]
    );
    let query = app.post("/signup?limit=99").json(&json!({})).await;
    assert!(query.assert_status(400).text().contains("limit"));

    let good = json!({"displayName": "ada", "email": null, "country": "DK", "age": 3, "addresses": [], "role": "user"});
    app.post("/signup?limit=5")
        .json(&good)
        .await
        .assert_status(201);
}

#[scafra::test]
async fn internal_errors_reveal_only_a_trace_id(app: TestApp) {
    for path in ["/broken", "/panic"] {
        let response = app.get(path).await.assert_status(500);
        assert!(!response.text().contains("secret"), "{}", response.text());
        let problem: Value = response.json();
        assert_eq!(problem["status"], 500);
        assert!(!problem["traceId"].as_str().unwrap().is_empty());
    }
}

#[scafra::test]
async fn responses_are_safe_by_default(app: TestApp) {
    let response = app.get("/greet/Ada").await;
    for (name, value) in [
        ("x-content-type-options", "nosniff"),
        ("x-frame-options", "DENY"),
        ("referrer-policy", "no-referrer"),
        ("x-app", "showcase"),
    ] {
        assert_eq!(response.header(name), Some(value), "{name}");
    }
    assert!(response.header("x-request-id").is_some());

    let allowed = app
        .get("/greet/Ada")
        .header("origin", "https://shop.example.com")
        .await;
    assert_eq!(
        allowed.header("access-control-allow-origin"),
        Some("https://shop.example.com")
    );
    let other = app
        .get("/greet/Ada")
        .header("origin", "https://evil.example.com")
        .await;
    assert_eq!(other.header("access-control-allow-origin"), None);

    app.post("/methods")
        .body("x".repeat(1001))
        .await
        .assert_status(413);
    let compressed = app
        .as_user("ada")
        .get("/openapi.json")
        .header("accept-encoding", "gzip")
        .await;
    assert_eq!(compressed.header("content-encoding"), Some("gzip"));
}

#[scafra::test]
async fn the_api_description_follows_the_code(app: TestApp) {
    let document: Value = app
        .as_user("ada")
        .get("/openapi.json")
        .await
        .assert_status(200)
        .json();
    assert_eq!(document["info"]["title"], "showcase");
    assert_eq!(document["info"]["version"], "3.1.4");
    let greet = &document["paths"]["/greet/{name}"]["get"];
    assert_eq!(greet["summary"], "Greets a person");
    assert!(greet["description"]
        .as_str()
        .unwrap()
        .contains("Uses a component from another crate."));
    let name = &document["components"]["schemas"]["Signup"]["properties"]["displayName"];
    assert_eq!(
        (&name["minLength"], &name["maxLength"]),
        (&json!(2), &json!(5))
    );
}

#[scafra::test]
async fn metrics_count_requests_by_route(app: TestApp) {
    for name in ["a", "b"] {
        app.get(&format!("/greet/{name}")).await;
    }
    app.get("/broken").await;
    let metrics = app.as_user("ada").get("/metrics").await.text();
    let line = |needles: &[&str]| {
        metrics
            .lines()
            .any(|line| needles.iter().all(|needle| line.contains(needle)))
    };
    assert!(
        line(&["duration_seconds_count", "/greet/{name}", "200", " 2"]),
        "{metrics}"
    );
    assert!(
        line(&["duration_seconds_count", "/broken", "500", " 1"]),
        "{metrics}"
    );
}
