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

/// Who the code that runs is for, as a service would ask.
fn whoami() -> (Option<String>, Option<String>) {
    let user = CurrentUser::current().and_then(|user| user.name().map(str::to_owned));
    let tenant = scafra::data::Tenant::current().map(|tenant| tenant.name().to_owned());
    (user, tenant)
}

/// Answers each message with the user and the tenant of the running work.
#[get("/whoami")]
#[authenticated]
async fn whoami_socket(socket: Socket) -> Response {
    socket.open(|mut connection| async move {
        while connection.receive_text().await.is_some() {
            connection.send_json(&whoami()).await?;
        }
        Ok(())
    })
}

/// The same as events, until the client goes.
#[get("/whoami/events")]
#[authenticated]
async fn whoami_events(live: LiveEvents) -> Response {
    live.run(|sender| async move {
        sender.send_json("whoami", &whoami()).await?;
        std::future::pending().await
    })
}

/// The tenant of work for a user whose login has run out, as in the last
/// moment of a socket.
#[get("/whoami/expired")]
#[authenticated]
async fn whoami_expired(user: CurrentUser) -> Json<Option<String>> {
    let past = std::time::SystemTime::UNIX_EPOCH;
    let tenant = user.with_expiry(past).run(async { whoami().1 }).await;
    Json(tenant)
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
    async fn an_open_socket_knows_the_user_and_the_tenant(app: TestApp) {
        let ada = app.as_user("ada").with_tenant("north");
        let mut socket = ada.socket("/whoami").await.expect("a socket");
        socket.send_text("?").await;
        let known = socket
            .receive_json::<(Option<String>, Option<String>)>()
            .await;
        let names = (Some("ada".to_owned()), Some("north".to_owned()));
        assert_eq!(known, Some(names));
    }

    #[scafra::test]
    async fn events_know_the_user_and_the_tenant(app: TestApp) {
        let ada = app.as_user("ada").with_tenant("north");
        let stopper = app.clone();
        let (events, ()) = tokio::join!(async { ada.get("/whoami/events").await }, async {
            tokio::time::sleep(Duration::from_millis(300)).await;
            stopper.stop().await;
        });
        let expected = r#"event: whoami
data: ["ada","north"]

"#;
        assert_eq!(events.text(), expected);
    }

    #[scafra::test(server, config(
        "data.tenants.from" = "header",
        "data.tenants.header" = "X-Tenant"
    ))]
    async fn a_socket_stays_with_the_tenant_of_a_gateway(app: TestApp) {
        let ada = app.as_user("ada");
        let socket = ada.socket_with("/whoami", &[("x-tenant", "north")]).await;
        let mut socket = socket.expect("a socket");
        socket.send_text("?").await;
        let known = socket
            .receive_json::<(Option<String>, Option<String>)>()
            .await;
        let names = (Some("ada".to_owned()), Some("north".to_owned()));
        assert_eq!(known, Some(names));
    }

    /// Longer than any of these tests takes, so a test fails and does not hang.
    const WAIT: Duration = Duration::from_secs(10);

    /// A user of another tenant does not get the one that the gateway names,
    /// also not when the login has run out.
    #[scafra::test(config(
        "data.tenants.from" = "header",
        "data.tenants.header" = "X-Tenant"
    ))]
    async fn an_expired_user_does_not_get_another_tenant(app: TestApp) {
        let bob = app.as_user("bob").with_tenant("south");
        let asks = bob.get("/whoami/expired").header("X-Tenant", "north");
        assert_eq!(asks.await.assert_status(200).text(), "null");
    }

    const ADA: [(&str, &str); 2] = [("name", "ada"), ("password", "correct horse")];

    async fn signed_in(app: &TestApp) -> TestApp {
        app.post("/users").form(&ADA).await.assert_status(201);
        let ada = app.browser();
        ada.post("/login").form(&ADA).await.assert_status(204);
        ada
    }

    /// A session ends after 30 minutes without a request.
    #[scafra::test(server)]
    async fn a_socket_closes_when_the_session_runs_out(app: TestApp) {
        let ada = signed_in(&app).await;
        let cookie = ada.cookie("__Host-session").expect("a session");
        let cookie = format!("__Host-session={cookie}");
        let socket = app.socket_with("/whoami", &[("cookie", &cookie)]).await;
        let mut socket = socket.expect("a socket");
        let whoami = (Some("ada".to_owned()), None);
        socket.send_text("?").await;
        let known = socket
            .receive_json::<(Option<String>, Option<String>)>()
            .await;
        assert_eq!(known.as_ref(), Some(&whoami));
        app.advance(Duration::from_secs(29 * 60)).await;
        socket.send_text("?").await;
        let known = socket
            .receive_json::<(Option<String>, Option<String>)>()
            .await;
        assert_eq!(known.as_ref(), Some(&whoami), "still signed in");
        app.advance(Duration::from_secs(60)).await;
        let closed = tokio::time::timeout(WAIT, socket.receive_text()).await;
        assert_eq!(closed, Ok(None), "closed with the session");
        // The session itself has ended too.
        app.socket_with("/whoami", &[("cookie", &cookie)])
            .await
            .expect_err("a login is needed");
    }

    #[scafra::test(server, config("server.login_expiry" = "forget"))]
    async fn a_socket_can_stay_open_without_the_user(app: TestApp) {
        let ada = signed_in(&app).await;
        let cookie = ada.cookie("__Host-session").expect("a session");
        let cookie = format!("__Host-session={cookie}");
        let socket = app.socket_with("/whoami", &[("cookie", &cookie)]).await;
        let mut socket = socket.expect("a socket");
        app.advance(Duration::from_secs(30 * 60)).await;
        socket.send_text("?").await;
        let known = tokio::time::timeout(WAIT, socket.receive_json()).await;
        let nobody: (Option<String>, Option<String>) = (None, None);
        assert_eq!(known, Ok(Some(nobody)), "open, and for nobody");
    }

    #[scafra::test]
    async fn events_end_when_the_session_runs_out(app: TestApp) {
        let ada = signed_in(&app).await;
        let mover = app.clone();
        let (events, ()) = tokio::join!(
            async { tokio::time::timeout(WAIT, ada.get("/whoami/events")).await },
            async {
                tokio::time::sleep(Duration::from_millis(300)).await;
                mover.advance(Duration::from_secs(30 * 60)).await;
            }
        );
        let expected = r#"event: whoami
data: ["ada",null]

"#;
        let events = events.expect("the events end with the session");
        assert_eq!(events.text(), expected);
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
