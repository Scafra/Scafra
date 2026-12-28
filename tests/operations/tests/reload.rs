//! The configuration changes while the application runs.
#![cfg(unix)]

mod process;

use std::{fs, path::Path, time::Duration};

use process::{free_port, Application};
use reqwest::{Client, StatusCode};
use serde_json::{json, Value};

const TOKEN: &str = "a-token-for-the-tests";

fn write(folder: &Path, desk: &str, level: &str) {
    let base = include_str!("../application.yaml");
    let text = format!("{base}desk: {{ people: {desk} }}\nlogging: {{ level: {level} }}\n");
    // As Kubernetes does it: the new file takes the place of the old one.
    fs::write(folder.join("next"), text).unwrap();
    fs::rename(folder.join("next"), folder.join("application.yaml")).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_value_is_used_without_a_restart_and_a_wrong_one_is_refused() {
    let folder = std::env::temp_dir().join(format!("scafra-reload-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    write(&folder, "2", "info");
    let port = free_port().to_string();
    let application = Application::start_at(
        &[
            ("SCAFRA_CONFIG_DIR", folder.to_str().unwrap()),
            ("SCAFRA_CONFIGURATION_RELOAD_SECONDS", "1"),
            (
                "SCAFRA_ACTUATOR_ENDPOINTS",
                "health,ready,loggers,configuration",
            ),
            ("SCAFRA_ACTUATOR_PORT", &port),
            ("SCAFRA_ACTUATOR_SECURITY_ENABLED", "true"),
            ("SCAFRA_ACTUATOR_SECURITY_BEARER_TOKEN", TOKEN),
        ],
        Some(&port),
    )
    .await;
    let client = Client::new();
    let desk = || async {
        let answer = client.get(application.url("/desk")).send().await.unwrap();
        answer.text().await.unwrap()
    };
    let filter = || async {
        let request = client.get(format!("http://127.0.0.1:{port}/actuator/loggers"));
        let answer = request.bearer_auth(TOKEN).send().await.unwrap();
        answer.json::<Value>().await.unwrap()["filter"].clone()
    };
    assert_eq!(desk().await, "2");
    assert_eq!(filter().await, "info");

    // Nobody asks for it: the files are read again.
    write(&folder, "3", "debug");
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while desk().await != "3" {
        assert!(std::time::Instant::now() < deadline, "nothing changed");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(filter().await, "debug");

    // An operator asks for it, and reads what is wrong.
    write(&folder, "50", "warn");
    let reload = || async {
        client
            .post(format!(
                "http://127.0.0.1:{port}/actuator/configuration/reload"
            ))
            .bearer_auth(TOKEN)
            .json(&json!({}))
            .send()
            .await
            .unwrap()
    };
    let refused = reload().await;
    assert!(refused.status().is_client_error());
    let text = refused.text().await.unwrap();
    // The line of the file, but not the folder of the server.
    let line = include_str!("../application.yaml").lines().count() + 1;
    assert!(
        text.contains(&format!(
            "`desk.people` from `application.yaml:{line}`: must be between 1 and 9"
        )),
        "{text}"
    );
    assert!(!text.contains(folder.to_str().unwrap()), "{text}");
    assert_eq!(desk().await, "3");
    assert_eq!(filter().await, "debug");

    write(&folder, "4", "info");
    assert_eq!(reload().await.status(), StatusCode::OK);
    assert_eq!(desk().await, "4");
    assert_eq!(filter().await, "info");
    application.stop().await;
    fs::remove_dir_all(folder).unwrap();
}
