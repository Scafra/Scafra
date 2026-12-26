//! Sockets, events, files and limits.

use std::net::SocketAddr;

use scafra::{
    prelude::*,
    web::axum::{extract::ConnectInfo, http::request::Parts},
};

#[derive(serde::Deserialize, serde::Serialize, Debug, PartialEq)]
pub struct Said {
    from: String,
    text: String,
}

/// Repeats what it hears.
#[get("/chat")]
#[authenticated]
async fn chat(socket: Socket, user: CurrentUser) -> Response {
    let from = user.name().unwrap_or("nobody").to_owned();
    socket.open(move |mut connection| async move {
        while let Some(text) = connection.receive_text().await {
            let from = from.clone();
            connection.send_json(&Said { from, text }).await?;
        }
        Ok(())
    })
}

#[get("/countdown")]
#[public]
async fn countdown(live: LiveEvents) -> Response {
    live.run(|sender| async move {
        for second in (1..=3).rev() {
            sender.send_json("second", &second).await?;
        }
        Ok(())
    })
}

/// Never ends by itself.
#[get("/forever")]
#[public]
async fn forever(live: LiveEvents) -> Response {
    live.run(|sender| async move {
        sender.send_json("begin", &true).await?;
        std::future::pending().await
    })
}

#[post("/sign-in")]
#[public]
#[limits(rate = "3/1m")]
async fn sign_in() -> &'static str {
    "ok"
}

#[get("/export")]
#[authenticated]
#[limits(rate = "1/1h", by = user)]
async fn export() -> &'static str {
    "ok"
}

fn tenant(parts: &Parts) -> Option<String> {
    let tenant = parts.headers.get("x-tenant")?;
    Some(tenant.to_str().ok()?.to_owned())
}

#[get("/tenants/report")]
#[public]
#[limits(rate = "1/1h", by = tenant)]
async fn report(client: ClientIp) -> String {
    client.0.to_string()
}

/// The extractor of Axum itself.
#[get("/peer")]
#[public]
async fn peer(ConnectInfo(peer): ConnectInfo<SocketAddr>) -> String {
    peer.ip().to_string()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use scafra::test::TestApp;

    use super::Said;

    #[scafra::test(server)]
    async fn a_socket_knows_the_user(app: TestApp) {
        let refused = app.socket("/chat").await.expect_err("a login is needed");
        assert_eq!(refused.status, 401);
        let mut chat = app.as_user("ada").socket("/chat").await.expect("a socket");
        chat.send_text("hello").await;
        let said = chat.receive_json::<Said>().await.expect("an answer");
        assert_eq!((said.from.as_str(), said.text.as_str()), ("ada", "hello"));
        // The socket is closed, so stopping does not wait for the client.
        let stopper = app.clone();
        let (closed, ()) = tokio::join!(chat.receive_text(), stopper.stop());
        assert_eq!(closed, None);
    }

    #[scafra::test(server)]
    async fn a_route_knows_the_connection(app: TestApp) {
        assert_eq!(app.get("/peer").await.text(), "127.0.0.1");
    }

    #[scafra::test(server)]
    async fn a_page_on_another_site_cannot_open_a_socket(app: TestApp) {
        let ada = app.as_user("ada");
        let own = format!("http://{}", app.address());
        ada.socket_with("/chat", &[("origin", &own)])
            .await
            .expect("the page of the application");
        for origin in ["https://evil.example", "null"] {
            let refused = ada
                .socket_with("/chat", &[("origin", origin)])
                .await
                .expect_err("another site");
            assert_eq!(refused.status, 403);
        }
    }

    #[scafra::test]
    async fn events_are_sent_and_end(app: TestApp) {
        let events = app.get("/countdown").await.assert_status(200);
        assert_eq!(events.header("content-type"), Some("text/event-stream"));
        assert!(events.text().starts_with("event: second\ndata: 3\n\n"));
        assert_eq!(events.text().matches("event: second").count(), 3);
    }

    #[scafra::test(server)]
    async fn events_end_when_the_application_stops(app: TestApp) {
        let stopper = app.clone();
        let (events, ()) = tokio::join!(async { app.get("/forever").await }, async {
            tokio::time::sleep(Duration::from_millis(300)).await;
            stopper.stop().await;
        });
        assert_eq!(events.text(), "event: begin\ndata: true\n\n");
    }

    #[scafra::test]
    async fn an_address_can_call_so_often(app: TestApp) {
        for _ in 0..3 {
            app.post("/sign-in").await.assert_status(200);
        }
        let refused = app.post("/sign-in").await.assert_status(429);
        assert_eq!(refused.header("retry-after"), Some("20"));
        assert_eq!(
            refused.json::<serde_json::Value>()["code"],
            "too_many_requests"
        );
        app.get("/countdown").await.assert_status(200);
        app.advance(Duration::from_secs(20)).await;
        app.post("/sign-in").await.assert_status(200);
        app.post("/sign-in").await.assert_status(429);
    }

    #[scafra::test]
    async fn users_and_tenants_are_counted_by_themselves(app: TestApp) {
        app.as_user("ada").get("/export").await.assert_status(200);
        app.as_user("ada").get("/export").await.assert_status(429);
        app.as_user("bob").get("/export").await.assert_status(200);
        let report = |tenant| app.get("/tenants/report").header("x-tenant", tenant);
        report("a").await.assert_status(200);
        report("a").await.assert_status(429);
        report("b").await.assert_status(200);
        for _ in 0..2 {
            app.get("/tenants/report").await.assert_status(200);
        }
    }

    #[scafra::test(config("server.rate_limit" = "2/1m", "server.trusted_proxies" = "[127.0.0.1]"))]
    async fn the_whole_application_can_have_a_limit(app: TestApp) {
        let from = |address| {
            app.get("/tenants/report")
                .header("x-forwarded-for", address)
        };
        assert_eq!(
            from("203.0.113.1").await.assert_status(200).text(),
            "203.0.113.1"
        );
        from("203.0.113.1").await.assert_status(200);
        from("203.0.113.1").await.assert_status(429);
        from("203.0.113.2").await.assert_status(200);
        assert_eq!(
            app.get("/tenants/report").await.assert_status(200).text(),
            "127.0.0.1"
        );
    }

    #[scafra::test]
    async fn files_are_kept_by_the_browser(app: TestApp) {
        let address = scafra::asset("js/shop.js");
        assert!(address.starts_with("/static/js/shop.") && address != "/static/js/shop.js");
        let file = app.get(&address).await.assert_status(200);
        assert_eq!(file.text(), "console.log(\"shop\");\n");
        assert_eq!(
            file.header("content-type"),
            Some("text/javascript; charset=utf-8")
        );
        assert!(file
            .header("cache-control")
            .is_some_and(|value| value.contains("immutable")));

        let plain = app.get("/static/app.css").await.assert_status(200);
        assert_eq!(plain.header("cache-control"), Some("no-cache"));
        let tag = plain.header("etag").expect("a tag");
        app.get("/static/app.css")
            .header("if-none-match", tag)
            .await
            .assert_status(304);
        app.get("/favicon.ico").await.assert_status(200);
        for missing in [
            "/static/.secret",
            "/static/../Cargo.toml",
            "/static/%2e%2e/Cargo.toml",
            "/static/js",
        ] {
            app.get(missing).await.assert_status(404);
        }
    }
}
