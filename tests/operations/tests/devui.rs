//! The pages for the developer.
#![cfg(unix)]

mod process;

use process::Application;
use reqwest::{Client, StatusCode};
use serde_json::{json, Value};

#[tokio::test(flavor = "multi_thread")]
async fn the_dev_ui_shows_the_statements_of_each_request() {
    let application = Application::start(&[]).await;
    let client = Client::new();
    let page = client
        .get(application.url("/_scafra"))
        .send()
        .await
        .unwrap();
    assert_eq!(page.status(), StatusCode::OK);
    assert!(page.headers()["content-security-policy"]
        .to_str()
        .unwrap()
        .contains("script-src 'self'"));

    let overview = client
        .get(application.url("/_scafra/api"))
        .send()
        .await
        .unwrap();
    let overview = overview.json::<Value>().await.unwrap();
    assert_eq!(overview["name"], "operations");
    assert_eq!(
        overview["health"][0],
        json!({"name": "database", "up": true})
    );
    let names = overview["reports"].to_string();
    for name in [
        "components",
        "routes",
        "configuration",
        "requests",
        "jobs",
        "migrations",
    ] {
        assert!(names.contains(name), "{name} is missing in {names}");
    }

    client.get(application.url("/notes")).send().await.unwrap();
    client
        .get(application.url("/one-by-one"))
        .send()
        .await
        .unwrap();
    let requests = client
        .get(application.url("/_scafra/api/requests"))
        .send()
        .await
        .unwrap();
    let requests = requests.json::<Value>().await.unwrap();
    let of = |route: &str| {
        let all = requests.as_array().unwrap();
        all.iter()
            .find(|request| request["route"] == route)
            .unwrap()
            .clone()
    };
    let notes = of("/notes");
    assert_eq!(
        (&notes["statements"], &notes["warning"]),
        (&json!(1), &json!(""))
    );
    assert!(notes["sql"][0]["sql"].as_str().unwrap().contains("from"));
    let one_by_one = of("/one-by-one");
    assert_eq!(one_by_one["statements"], 6);
    assert!(one_by_one["warning"].as_str().unwrap().contains("6 times"));

    let run = client
        .post(application.url("/_scafra/api/jobs/run"))
        .header("x-scafra-dev", "1")
        .json(&json!({"name": "count"}));
    assert_eq!(run.send().await.unwrap().status(), StatusCode::OK);
    application.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn it_can_be_turned_off() {
    let application = Application::start(&[("SCAFRA_DEVUI_ENABLED", "false")]).await;
    let page = Client::new()
        .get(application.url("/_scafra"))
        .send()
        .await
        .unwrap();
    assert_eq!(page.status(), StatusCode::NOT_FOUND);
    application.stop().await;
}
