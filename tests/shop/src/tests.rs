use std::time::Duration;

use scafra::{test::TestApp, KeptEvents};

use crate::orders::{NewOrder, Order, OrderPlaced, Status};

fn new_order(customer: &str, products: &[&str]) -> NewOrder {
    NewOrder {
        customer: customer.to_owned(),
        total: 250,
        products: products.iter().map(|name| (*name).to_owned()).collect(),
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Found {
    items: Vec<serde_json::Value>,
    has_next: bool,
}

#[scafra::test]
async fn listeners_run_with_the_transaction_after_it_and_beside_it(app: TestApp) {
    let new = new_order("ada", &["pen", "paper"]);
    let order: Order = app
        .post("/orders")
        .json(&new)
        .await
        .assert_status(201)
        .json();
    assert_eq!(order.status, Status::Open);
    // The caller waits for the listener after the commit.
    let totals: serde_json::Value = app.get("/sales").await.json();
    assert_eq!(totals, serde_json::json!({"sales": 1, "total": 250}));
    // The mail is sent by a task of its own.
    let mut mails = Vec::new();
    for _ in 0..100 {
        mails = app.get("/mails").await.json::<Vec<String>>();
        if !mails.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
        std::future::ready(()).await;
    }
    assert_eq!(mails, ["ada"]);
    let placed = app.shared::<KeptEvents>().published::<OrderPlaced>();
    assert_eq!(placed.len(), 1);
    assert_eq!(placed[0].order.id, order.id);
}

#[scafra::test]
async fn a_failing_listener_undoes_the_order_and_stops_the_later_ones(app: TestApp) {
    let new = new_order("ada", &["pen", "sold out"]);
    app.post("/orders").json(&new).await.assert_status(404);
    let found: Found = app.get("/orders").await.json();
    assert!(found.items.is_empty());
    let totals: serde_json::Value = app.get("/sales").await.json();
    assert_eq!(totals["sales"], 0);
    assert!(app.get("/mails").await.json::<Vec<String>>().is_empty());
}

#[scafra::test]
async fn a_list_is_filtered_sorted_and_limited_by_the_client(app: TestApp) {
    for customer in ["ada", "bo", "cy"] {
        let new = new_order(customer, &["pen"]);
        app.post("/orders").json(&new).await.assert_status(201);
    }
    let found: Found = app.get("/orders?sort=-customer&size=2").await.json();
    assert_eq!((found.items.len(), found.has_next), (2, true));
    assert_eq!(found.items[0]["customer"], "cy");
    assert_eq!(found.items[0]["lines"][0]["product"], "pen");
    let found: Found = app
        .get("/orders?customer.ne=bo&status=open&total.gte=250&id.lt=3")
        .await
        .json();
    assert_eq!(found.items.len(), 1);

    for (query, message) in [
        ("version=1", "is unknown; use one of `id`, `customer`"),
        ("total=many", "\"total\""),
        ("status=lost", "\"status\""),
        ("total.like=1", "unknown comparison"),
        ("size=x", "\"size\""),
    ] {
        let response = app
            .get(&format!("/orders?{query}"))
            .await
            .assert_status(400);
        assert!(response.text().contains(message), "{}", response.text());
    }
}

#[scafra::test]
async fn an_old_version_is_answered_with_409(app: TestApp) {
    let new = new_order("ada", &[]);
    let order: Order = app.post("/orders").json(&new).await.json();
    let changed = Order {
        status: Status::Paid,
        ..order.clone()
    };
    let path = format!("/orders/{}", order.id);
    let saved: Order = app
        .put(&path)
        .json(&changed)
        .await
        .assert_status(200)
        .json();
    assert_eq!((saved.version, saved.status), (2, Status::Paid));
    let answer = app.put(&path).json(&changed).await.assert_status(409);
    assert!(answer.text().contains("stale_version"), "{}", answer.text());
}

#[scafra::test]
async fn versions_have_their_own_paths(app: TestApp) {
    assert_eq!(app.get("/api/v1/products/7").await.text(), "7");
    assert_eq!(app.get("/api/v2/products/7").await.text(), "\"product 7\"");
    assert_eq!(app.get("/v1/brands").await.text(), "acme");
    app.get("/api/v3/products/7").await.assert_status(404);
    app.get("/api/products/7").await.assert_status(404);
    let document: serde_json::Value = app.get("/openapi.json").await.json();
    assert!(document["paths"]["/api/v1/products/{id}"]["get"].is_object());
}

#[scafra::test(config(
    "server.versioning.by" = "header",
    "server.versioning.default" = 2,
    "server.versioning.deprecated" = r#"[{"version":1,"since":"2026-01-31","sunset":"2027-01-01","link":"https://example.com/v2"}]"#
))]
async fn a_header_chooses_the_version(app: TestApp) {
    let with = |version: &str| {
        app.get("/api/products/7?x=1")
            .header("x-api-version", version)
    };
    let old = with("1").await.assert_status(200);
    assert_eq!(old.text(), "7");
    assert_eq!(old.header("deprecation"), Some("@1769817600"));
    assert_eq!(old.header("sunset"), Some("Fri, 01 Jan 2027 00:00:00 GMT"));
    assert!(old
        .header("link")
        .unwrap()
        .contains("https://example.com/v2"));
    let new = with("v2").await;
    assert_eq!(new.text(), "\"product 7\"");
    assert_eq!(new.header("deprecation"), None);
    assert!(new.header("vary").unwrap().contains("x-api-version"));
    assert_eq!(app.get("/api/products/7").await.text(), "\"product 7\"");
    let unknown = with("9").await.assert_status(400);
    assert!(
        unknown.text().contains("versions: 1, 2"),
        "{}",
        unknown.text()
    );
    assert_eq!(
        unknown.header("content-type"),
        Some("application/problem+json")
    );
    assert_eq!(unknown.header("x-content-type-options"), Some("nosniff"));
    let vary = unknown.headers.get_all("vary").iter();
    assert!(vary
        .map(|value| value.to_str().unwrap())
        .any(|name| name == "x-api-version"));
    with("latest").await.assert_status(400);
    // The path is not a second way in.
    app.get("/api/v1/products/7").await.assert_status(404);
    // Routes without a version are as they were.
    app.get("/orders").await.assert_status(200);
    let document: serde_json::Value = app.get("/openapi.json").await.json();
    let operation = &document["paths"]["/api/products/{id}"]["get"];
    assert_eq!(operation["parameters"][1]["name"], "x-api-version");
    assert_eq!(
        operation["parameters"][1]["schema"]["enum"],
        serde_json::json!([1, 2])
    );
}

#[scafra::test(config("server.versioning.by" = "query"))]
async fn a_query_parameter_chooses_the_version(app: TestApp) {
    assert_eq!(app.get("/brands?version=2").await.text(), "acme");
    app.get("/brands").await.assert_status(400);
}

#[scafra::test(config("server.versioning.by" = "media-type"))]
async fn the_media_type_chooses_the_version(app: TestApp) {
    let answer = app
        .get("/api/products/7")
        .header("accept", "application/json; version=1")
        .await;
    assert_eq!(answer.text(), "7");
}

#[scafra::test(config("app.files.directory" = "target/files-test"))]
async fn files_are_received_and_sent(app: TestApp) {
    let content = vec![7_u8; 3 * 1024 * 1024];
    let size: u64 = app
        .put("/files/1")
        .body(content.clone())
        .await
        .assert_status(200)
        .json();
    assert_eq!(size, content.len() as u64);
    let answer = app.get("/files/1").await.assert_status(200);
    assert_eq!(answer.header("content-length"), Some("3145728"));
    assert!(answer
        .header("content-disposition")
        .unwrap()
        .contains("filename*=UTF-8''Billede%20%C3%A6.bin"));
    app.get("/files/2").await.assert_status(404);

    let form = |file: &str| {
        let part = |name: &str, value: &str| {
            format!("--x\r\ncontent-disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n")
        };
        app.post("/pictures")
            .header("content-type", "multipart/form-data; boundary=x")
            .body(format!(
                "{}{}--x--\r\n",
                part("title", "sea"),
                part("file", file)
            ))
    };
    let answer = form("12345").await.assert_status(200);
    assert_eq!(answer.json::<String>(), "sea: 5");
    form(&"1".repeat(20_000)).await.assert_status(413);
    app.post("/pictures").body("x").await.assert_status(415);
    // Other routes keep the limit of the application.
    app.post("/orders").body(content).await.assert_status(413);
}

/// The same calls as in memory, and the port is there for other clients.
#[scafra::test(server)]
async fn a_test_can_use_a_real_port(app: TestApp) {
    let new = new_order("ada", &["pen"]);
    app.post("/orders").json(&new).await.assert_status(201);
    let found: Found = app.get("/orders").await.json();
    assert_eq!(found.items.len(), 1);
    let answer = app.get("/orders?total=many").await.assert_status(400);
    assert_eq!(
        answer.header("content-type"),
        Some("application/problem+json")
    );
    assert!(std::net::TcpStream::connect(app.address()).is_ok());
}

#[scafra::test]
async fn modules_do_not_need_each_other(app: TestApp) {
    app.assert_no_module_cycle();
    assert_eq!(app.get("/stock/free").await.json::<u32>(), 6);
}

#[scafra::test(config("actuator.endpoints" = "info"))]
async fn info_comes_from_the_application(app: TestApp) {
    let info: serde_json::Value = app.get("/info").await.json();
    assert_eq!(info["name"], "shop");
    assert_eq!(info["version"], "1.2.3");
    assert!(info["builtAt"].as_str().unwrap().ends_with('Z'), "{info}");
}

type Upkeep = (u32, u32, u32, Vec<String>);

#[scafra::test]
async fn jobs_follow_the_clock_of_the_test(app: TestApp) {
    app.advance(Duration::from_secs(3600)).await;
    let (_, refreshes, _, jobs) = app.get("/upkeep").await.json::<Upkeep>();
    assert_eq!(refreshes, 1);
    assert_eq!(
        jobs,
        [
            "close_the_day: 0 3 * * * (Europe/Copenhagen)",
            "refresh: every 3600s"
        ]
    );
    // What was missed is made up for once.
    app.advance(Duration::from_secs(24 * 3600)).await;
    let (nights, refreshes, imports, _) = app.get("/upkeep").await.json::<Upkeep>();
    assert_eq!((refreshes, imports), (2, 0));
    assert!(nights >= 1);
    app.run_job("close_the_day").await;
    assert_eq!(app.get("/upkeep").await.json::<Upkeep>().0, nights + 1);
}

#[scafra::test(
    config("jobs.tasks.refresh.every" = "30m"),
    config("jobs.tasks.close_the_day.enabled" = "false"),
    config("import.enabled" = "true")
)]
async fn the_configuration_changes_jobs(app: TestApp) {
    app.advance(Duration::from_secs(1800)).await;
    let (_, refreshes, imports, jobs) = app.get("/upkeep").await.json::<Upkeep>();
    assert_eq!((refreshes, imports), (1, 1));
    assert!(
        jobs.contains(&"refresh: every 1800s".to_owned()),
        "{jobs:?}"
    );
    assert!(!jobs.iter().any(|job| job.contains("close")), "{jobs:?}");
}

#[scafra::test]
async fn answers_are_compared_with_the_document(app: TestApp) {
    let app = app.with_contract();
    let new = new_order("ada", &["pen"]);
    let order: Order = app
        .post("/orders")
        .json(&new)
        .await
        .assert_status(201)
        .json();
    app.put(&format!("/orders/{}", order.id))
        .json(&order)
        .await
        .assert_status(200);
    app.get("/orders?size=5").await.assert_status(200);
    app.put("/orders/99999")
        .json(&order)
        .await
        .assert_status(404);
}

#[scafra::test]
#[should_panic(expected = "body[0].size is string, and the document has integer")]
async fn an_answer_that_is_not_as_documented_fails_the_test(app: TestApp) {
    app.with_contract().get("/labels").await;
}
