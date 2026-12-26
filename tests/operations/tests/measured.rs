//! Measurements of the application, over HTTPS without a proxy.
#![cfg(unix)]

mod process;

use process::{free_port, Application};
use reqwest::{Certificate, Client, StatusCode};

#[tokio::test(flavor = "multi_thread")]
async fn measurements_have_labels_with_known_values() {
    let made = rcgen::generate_simple_self_signed(["127.0.0.1".to_owned()]).unwrap();
    let folder = std::env::temp_dir().join(format!("scafra-certificate-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let (certificate, key) = (folder.join("server.crt"), folder.join("server.key"));
    std::fs::write(&certificate, made.cert.pem()).unwrap();
    std::fs::write(&key, made.signing_key.serialize_pem()).unwrap();
    let port = free_port().to_string();
    let application = Application::start_at(
        &[
            (
                "SCAFRA_SERVER_TLS_CERTIFICATE",
                certificate.to_str().unwrap(),
            ),
            ("SCAFRA_SERVER_TLS_KEY", key.to_str().unwrap()),
            ("SCAFRA_ACTUATOR_ENDPOINTS", "health,ready,metrics"),
            ("SCAFRA_ACTUATOR_PORT", &port),
        ],
        Some(&port),
    )
    .await;
    let trusted = Certificate::from_pem(made.cert.pem().as_bytes()).unwrap();
    let client = Client::builder()
        .add_root_certificate(trusted)
        .build()
        .unwrap();
    let sales = |amount: &str| {
        application
            .url(&format!("/sales/{amount}"))
            .replace("http:", "https:")
    };
    for (amount, status) in [("3", 200), ("12", 200), ("0", 404)] {
        let answer = client.post(sales(amount)).send().await.unwrap();
        assert_eq!(answer.status().as_u16(), status);
        assert_eq!(answer.version(), reqwest::Version::HTTP_2);
    }
    assert!(Client::new()
        .get(application.url("/ready"))
        .send()
        .await
        .is_err());

    let metrics = Client::new().get(format!("http://127.0.0.1:{port}/metrics"));
    let metrics = metrics.send().await.unwrap();
    assert_eq!(metrics.status(), StatusCode::OK);
    let text = metrics.text().await.unwrap();
    for line in [
        r#"till_amount_total{channel="web",member="false"} 3"#,
        r#"till_amount_total{channel="front_desk",member="false"} 12"#,
        r#"till_sales_total{code_function_name="operations::sell",outcome="ok"} 2"#,
        r#"till_sales_total{code_function_name="operations::sell",outcome="error"} 1"#,
        r#"till_round_duration_seconds_count{code_function_name="operations::round",outcome="ok"} 2"#,
        r#"app_function_duration_seconds_count{code_function_name="operations::sell",outcome="ok"} 2"#,
    ] {
        assert!(text.contains(line), "{line}\n{text}");
    }
    application.stop().await;
    std::fs::remove_dir_all(folder).unwrap();
}
