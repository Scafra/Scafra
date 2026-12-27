//! In front of an old system.

use scafra::prelude::*;

/// Taken over already. The old system still has `DELETE`.
#[get("/invoices/{number}")]
#[public]
async fn invoice(Path(number): Path<u32>) -> String {
    format!("new {number}")
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use scafra::{
        test::TestApp,
        web::axum::{
            self,
            body::Bytes,
            http::{HeaderMap, Method, Uri},
            Json,
        },
    };
    use serde_json::{json, Value};

    /// Tells what it got.
    async fn old(
        method: Method,
        uri: Uri,
        headers: HeaderMap,
        body: Bytes,
    ) -> impl axum::response::IntoResponse {
        let headers = headers
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_str().unwrap().to_owned()))
            .collect::<BTreeMap<_, _>>();
        let answer = json!({
            "asked": format!("{method} {uri}"),
            "headers": headers,
            "length": body.len(),
        });
        let headers = [
            ("x-old", "yes"),
            ("connection", "x-hop"),
            ("x-hop", "1"),
            ("set-cookie", "old=1"),
        ];
        (axum::http::StatusCode::ACCEPTED, headers, Json(answer))
    }

    /// The port is in the configuration, so one test has all of it.
    #[scafra::test]
    async fn unknown_routes_go_to_the_old_system(app: TestApp) {
        app.get("/orders").await.assert_status(502);
        let port = tokio::net::TcpListener::bind("127.0.0.1:39181")
            .await
            .unwrap();
        let server = tokio::spawn(async move {
            axum::serve(port, axum::Router::new().fallback(old))
                .await
                .unwrap();
        });

        assert_eq!(
            app.get("/invoices/7").await.assert_status(200).text(),
            "new 7"
        );
        let deleted = app.delete("/invoices/7").await.assert_status(202);
        assert_eq!(deleted.json::<Value>()["asked"], "DELETE /old/invoices/7");

        let answer = app
            .as_user("ada")
            .with_roles(["clerk"])
            .post("/orders/a%2Fb//x?page=1&q=%C3%A6")
            .header("cookie", "a=1; __Host-session=secret; session=secret; b=2")
            .header("x-forwarded-user-token", "forged")
            .header("x-forwarded-for", "6.6.6.6")
            .header("x-forwarded-proto", "https")
            .header("x-real-ip", "6.6.6.6")
            .header("x-original-url", "/admin")
            .header("connection", "x-mine")
            .header("x-mine", "1")
            .header(
                "traceparent",
                "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01",
            )
            .body(vec![b'x'; 300_000])
            .await
            .assert_status(202);
        assert_eq!(answer.header("x-old"), Some("yes"));
        assert_eq!(answer.header("set-cookie"), Some("old=1"));
        assert_eq!(answer.header("x-hop"), None);
        let seen = answer.json::<Value>();
        assert_eq!(seen["asked"], "POST /old/orders/a%2Fb//x?page=1&q=%C3%A6");
        assert_eq!(seen["length"], 300_000);
        let headers = &seen["headers"];
        assert_eq!(headers["cookie"], "a=1; b=2");
        assert_eq!(headers["x-forwarded-for"], "127.0.0.1");
        assert_eq!(headers["x-forwarded-proto"], "http");
        assert_eq!(headers["host"], "127.0.0.1:39181");
        for name in ["x-mine", "x-real-ip", "x-original-url"] {
            assert_eq!(headers.get(name), None, "{name}");
        }
        let trace = headers["traceparent"].as_str().unwrap();
        assert!(
            trace.contains("0af7651916cd43dd8448eb211c80319c"),
            "{trace}"
        );

        // The test has a clock of its own.
        let mut rules = jsonwebtoken::Validation::default();
        rules.validate_exp = false;
        let user = jsonwebtoken::decode::<Value>(
            headers["x-forwarded-user-token"].as_str().unwrap(),
            &jsonwebtoken::DecodingKey::from_secret(b"only-for-tests-only-for-tests-1234"),
            &rules,
        );
        let user = user.unwrap().claims;
        assert_eq!(
            (&user["sub"], &user["roles"]),
            (&json!("ada"), &json!(["clerk"]))
        );

        // Only what is below `/old` was chosen.
        for path in [
            "/../admin",
            "/%2e%2e/admin",
            "/a/../../admin",
            "/..%5Cadmin/../../x",
            "/..",
            "/../older",
        ] {
            app.get(path).await.assert_status(404);
        }

        let nobody = app.get("/orders").await.json::<Value>();
        assert_eq!(nobody["headers"].get("x-forwarded-user-token"), None);
        server.abort();
    }
}
