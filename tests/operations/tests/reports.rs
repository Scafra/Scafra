//! What people can read and change while the application runs.
#![cfg(unix)]

mod process;

use process::{free_port, Application};
use reqwest::{Client, StatusCode};
use serde_json::{json, Value};

const TOKEN: &str = "a-token-for-the-tests";

async fn read(address: &str) -> Value {
    let answer = Client::new()
        .get(address)
        .bearer_auth(TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(answer.status(), StatusCode::OK, "{address}");
    answer.json().await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn every_report_can_be_read_on_a_port_of_its_own() {
    let port = free_port().to_string();
    let application = Application::start_at(
        &[
            ("SCAFRA_ACTUATOR_ENDPOINTS", "*"),
            ("SCAFRA_ACTUATOR_PORT", &port),
            ("SCAFRA_ACTUATOR_SECURITY_ENABLED", "true"),
            ("SCAFRA_ACTUATOR_SECURITY_BEARER_TOKEN", TOKEN),
            (
                "SCAFRA_SECURITY_BEARER_TOKEN",
                "a-secret-that-must-stay-hidden",
            ),
            ("SCAFRA_LOGGING_LEVEL", "info"),
        ],
        Some(&port),
    )
    .await;
    let at = |path: &str| format!("http://127.0.0.1:{port}{path}");
    let client = Client::new();

    // Nothing of it is on the port of the application.
    for path in ["/health", "/metrics", "/actuator", "/actuator/components"] {
        let answer = client.get(application.url(path)).send().await.unwrap();
        assert_eq!(answer.status(), StatusCode::NOT_FOUND, "{path}");
    }
    let closed = client.get(at("/actuator/components")).send().await.unwrap();
    assert_eq!(closed.status(), StatusCode::UNAUTHORIZED);

    let index = read(&at("/actuator")).await;
    let names = index["reports"]
        .as_array()
        .unwrap()
        .iter()
        .map(|report| report["name"].as_str().unwrap())
        .collect::<Vec<_>>();
    for name in [
        "components",
        "conditions",
        "configuration",
        "routes",
        "loggers",
        "migrations",
        "jobs",
    ] {
        assert!(names.contains(&name), "{name} is missing in {names:?}");
    }

    let components = read(&at("/actuator/components")).await;
    assert!(components["components"]
        .as_array()
        .unwrap()
        .iter()
        .any(|component| component["output"].as_str().unwrap().contains("Notebook")));

    let conditions = read(&at("/actuator/conditions")).await;
    assert_eq!(conditions[0]["met"], false);
    assert!(conditions[0]["condition"]
        .as_str()
        .unwrap()
        .contains("notes.archive"));

    let configuration = read(&at("/actuator/configuration")).await.to_string();
    assert!(configuration.contains("server.port"));
    assert!(
        !configuration.contains("must-stay-hidden"),
        "{configuration}"
    );
    assert!(!configuration.contains(TOKEN), "{configuration}");

    let routes = read(&at("/actuator/routes")).await;
    assert!(routes
        .as_array()
        .unwrap()
        .iter()
        .any(|route| route["path"] == "/notes"));

    let migrations = read(&at("/actuator/migrations")).await;
    assert_eq!(migrations[0]["state"], "applied");

    // A job can be started, and tells how it went.
    let jobs = read(&at("/actuator/jobs")).await;
    assert_eq!(
        (&jobs[0]["name"], &jobs[0]["runs"]),
        (&json!("count"), &json!(0))
    );
    let act =
        |path: &str, input: Value| client.post(at(path)).bearer_auth(TOKEN).json(&input).send();
    let ran = act("/actuator/jobs/run", json!({"name": "count"}))
        .await
        .unwrap();
    assert_eq!(ran.status(), StatusCode::OK);
    assert_eq!(read(&at("/actuator/jobs")).await[0]["runs"], 1);
    let unknown = act("/actuator/jobs/run", json!({"name": "nothing"}))
        .await
        .unwrap();
    assert_eq!(unknown.status(), StatusCode::UNPROCESSABLE_ENTITY);

    // The level of the log changes at once, and only with the token.
    let open = client
        .post(at("/actuator/loggers/set"))
        .json(&json!({"filter": "trace"}))
        .send()
        .await
        .unwrap();
    assert_eq!(open.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(read(&at("/actuator/loggers")).await["filter"], "info");
    client.get(application.url("/notes")).send().await.unwrap();
    let filter = json!({"filter": "info,scafra_web::observe=debug"});
    let changed = act("/actuator/loggers/set", filter.clone()).await.unwrap();
    assert_eq!(changed.status(), StatusCode::OK);
    assert_eq!(read(&at("/actuator/loggers")).await, filter);
    client.get(application.url("/notes")).send().await.unwrap();
    let wrong = act("/actuator/loggers/set", json!({"filter": "shop=loud"}))
        .await
        .unwrap();
    assert_eq!(wrong.status(), StatusCode::UNPROCESSABLE_ENTITY);

    let log = application.stop().await;
    assert_eq!(log.matches("request completed").count(), 1, "{log}");
    assert!(
        log.contains("scafra::audit") && log.contains("log_level_changed"),
        "{log}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_port_of_the_application_keeps_the_reports_closed() {
    let application = Application::start(&[("SCAFRA_ACTUATOR_ENDPOINTS", "*")]).await;
    let client = Client::new();
    for path in ["/actuator", "/actuator/configuration", "/actuator/loggers"] {
        let answer = client.get(application.url(path)).send().await.unwrap();
        assert_eq!(answer.status(), StatusCode::FORBIDDEN, "{path}");
    }
    let act = client
        .post(application.url("/actuator/jobs/run"))
        .json(&json!({"name": "count"}));
    assert_eq!(act.send().await.unwrap().status(), StatusCode::FORBIDDEN);
    let log = application.stop().await;
    assert!(log.contains("everybody can read /metrics"), "{log}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_port_of_its_own_can_be_read_without_a_token_but_not_used() {
    let port = free_port().to_string();
    let application = Application::start_at(
        &[
            ("SCAFRA_ACTUATOR_ENDPOINTS", "ready,routes,jobs"),
            ("SCAFRA_ACTUATOR_PORT", &port),
        ],
        Some(&port),
    )
    .await;
    let at = |path: &str| format!("http://127.0.0.1:{port}{path}");
    assert!(read(&at("/actuator/routes")).await.is_array());
    let client = Client::new();
    let hidden = client.get(at("/actuator/components")).send().await.unwrap();
    assert_eq!(hidden.status(), StatusCode::NOT_FOUND);
    let act = client
        .post(at("/actuator/jobs/run"))
        .json(&json!({"name": "count"}));
    assert_eq!(act.send().await.unwrap().status(), StatusCode::FORBIDDEN);
    application.stop().await;
}
