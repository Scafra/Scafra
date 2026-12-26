//! Users that sign in with a password.

use std::{collections::HashMap, sync::Mutex};

use scafra::{prelude::*, web::axum::Form};
use scafra_session::{Session, Sessions};

/// A user table would be here.
#[service]
pub struct Users {
    passwords: Passwords,
    #[state]
    hashes: Mutex<HashMap<String, String>>,
}

impl Users {
    fn hash_of(&self, name: &str) -> Option<String> {
        let hashes = self
            .hashes
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        hashes.get(name).cloned()
    }

    fn keep(&self, name: &str, hash: String) {
        let mut hashes = self
            .hashes
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        hashes.insert(name.to_owned(), hash);
    }
}

#[derive(serde::Deserialize)]
struct Login {
    name: String,
    password: String,
}

#[post("/users")]
#[public]
async fn register(users: Arc<Users>, Form(new): Form<Login>) -> Result<StatusCode> {
    let hash = users.passwords.hash(&new.password).await?;
    users.keep(&new.name, hash);
    Ok(StatusCode::CREATED)
}

#[post("/login")]
#[public]
async fn login(
    session: Session,
    users: Arc<Users>,
    audit: Audit,
    Form(login): Form<Login>,
) -> Result<StatusCode> {
    let hash = users.hash_of(&login.name);
    match users
        .passwords
        .check(&login.password, hash.as_deref())
        .await?
    {
        PasswordCheck::Wrong => {
            let event = AuditEvent::new("login_failed").user_name(&login.name);
            audit.record(event).await;
            return Ok(StatusCode::UNAUTHORIZED);
        }
        PasswordCheck::Right => {}
        PasswordCheck::Upgrade(hash) => users.keep(&login.name, hash),
    }
    session.login(CurrentUser::new(login.name).with_roles(["member"]))?;
    Ok(StatusCode::NO_CONTENT)
}

#[post("/logout")]
async fn logout(session: Session) -> StatusCode {
    session.logout();
    StatusCode::NO_CONTENT
}

#[post("/logout/everywhere")]
async fn logout_everywhere(user: CurrentUser, sessions: Sessions) -> Result<String> {
    let ended = sessions.end_all(user.name().unwrap_or_default()).await?;
    Ok(ended.to_string())
}

#[get("/")]
#[public]
async fn home(user: Option<CurrentUser>) -> String {
    match user.as_ref().and_then(CurrentUser::name) {
        Some(name) => format!("Hello {name}"),
        None => "Hello".to_owned(),
    }
}

#[get("/account")]
#[roles("member")]
async fn account(user: CurrentUser) -> String {
    user.name().unwrap_or_default().to_owned()
}

#[post("/basket/{product}")]
#[public]
async fn add_to_basket(session: Session, Path(product): Path<String>) -> Result<Json<Vec<String>>> {
    let mut basket = session.get::<Vec<String>>("basket").unwrap_or_default();
    basket.push(product);
    session.insert("basket", &basket)?;
    Ok(Json(basket))
}

#[get("/audit")]
#[roles("auditor")]
async fn events(database: Db) -> Result<Json<Vec<String>>> {
    let events = database
        .statement("select kind, user_name, request from scafra_audit")
        .fetch_all()
        .await?;
    let line = |event: &scafra::data::Fields<_>| {
        let text = |name| event.text(name).unwrap_or_default();
        format!("{} {} {}", text("kind"), text("user_name"), text("request"))
    };
    Ok(Json(events.iter().map(line).collect()))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use scafra::test::TestApp;

    const COOKIE: &str = "__Host-session";
    const ADA: [(&str, &str); 2] = [("name", "ada"), ("password", "correct horse")];

    async fn signed_in(app: &TestApp) -> TestApp {
        app.post("/users").form(&ADA).await.assert_status(201);
        let ada = app.browser();
        ada.post("/login").form(&ADA).await.assert_status(204);
        ada
    }

    #[scafra::test]
    async fn a_login_lasts_until_the_logout(app: TestApp) {
        let ada = signed_in(&app).await;
        assert_eq!(ada.get("/account").await.assert_status(200).text(), "ada");
        assert_eq!(ada.get("/").await.text(), "Hello ada");
        assert_eq!(app.get("/").await.text(), "Hello");
        let secret = ada.cookie(COOKIE).expect("a cookie");
        ada.post("/logout").await.assert_status(204);
        assert_eq!(ada.cookie(COOKIE), None);
        // A copy of the cookie is worth nothing now.
        app.get("/account")
            .header("cookie", &format!("{COOKIE}={secret}"))
            .await
            .assert_status(401);
    }

    #[scafra::test]
    async fn the_cookie_is_safe_and_changes_with_the_login(app: TestApp) {
        app.post("/users").form(&ADA).await.assert_status(201);
        let ada = app.browser();
        ada.post("/basket/pen").await.assert_status(200);
        let before = ada.cookie(COOKIE).expect("a cookie");
        let login = ada.post("/login").form(&ADA).await.assert_status(204);
        let cookie = login.header("set-cookie").expect("a cookie");
        for part in ["; Path=/", "; HttpOnly", "; Secure", "; SameSite=Lax"] {
            assert!(cookie.contains(part), "{cookie}");
        }
        assert_eq!(login.header("cache-control"), Some("no-store"));
        assert_ne!(ada.cookie(COOKIE), Some(before.clone()));
        app.get("/account")
            .header("cookie", &format!("{COOKIE}={before}"))
            .await
            .assert_status(401);
        // The basket was moved.
        let basket = ada.post("/basket/ink").await.json::<Vec<String>>();
        assert_eq!(basket, ["pen", "ink"]);
    }

    #[scafra::test]
    async fn another_site_cannot_use_the_cookie(app: TestApp) {
        let ada = signed_in(&app).await;
        let cookie = format!("{COOKIE}={}", ada.cookie(COOKIE).expect("a cookie"));
        let send = || app.post("/logout/everywhere").header("cookie", &cookie);
        send()
            .header("sec-fetch-site", "cross-site")
            .await
            .assert_status(403);
        send()
            .header("origin", "https://evil.example")
            .await
            .assert_status(403);
        send().await.assert_status(403);
        ada.get("/account").await.assert_status(200);
        // Nobody can be signed in as someone else by a page elsewhere.
        app.post("/login")
            .header("sec-fetch-site", "cross-site")
            .form(&ADA)
            .await
            .assert_status(403);
    }

    #[scafra::test]
    async fn a_session_ends_when_it_is_not_used_and_after_half_a_day(app: TestApp) {
        let ada = signed_in(&app).await;
        app.advance(Duration::from_secs(29 * 60)).await;
        ada.get("/account").await.assert_status(200);
        app.advance(Duration::from_secs(29 * 60)).await;
        ada.get("/account").await.assert_status(200);
        app.advance(Duration::from_secs(31 * 60)).await;
        ada.get("/account").header("accept", "*/*").await;
        assert_eq!(ada.get("/").await.text(), "Hello");

        ada.post("/login").form(&ADA).await.assert_status(204);
        for _ in 0..36 {
            assert_eq!(ada.get("/").await.text(), "Hello ada");
            app.advance(Duration::from_secs(20 * 60)).await;
        }
        assert_eq!(ada.get("/").await.text(), "Hello");
    }

    #[scafra::test]
    async fn all_devices_can_be_signed_out(app: TestApp) {
        let phone = signed_in(&app).await;
        let laptop = app.browser();
        laptop.post("/login").form(&ADA).await.assert_status(204);
        assert_eq!(phone.post("/logout/everywhere").await.text(), "2");
        assert_eq!(laptop.get("/").await.text(), "Hello");
    }

    #[scafra::test]
    async fn a_person_is_sent_to_the_login_and_a_program_is_not(app: TestApp) {
        let page = app.browser().get("/account?tab=1").await.assert_status(303);
        assert_eq!(
            page.header("location"),
            Some("/login?next=/account%3Ftab%3D1")
        );
        let part = app
            .browser()
            .get("/account")
            .header("hx-request", "true")
            .header("hx-current-url", "https://portal.example/?a=1")
            .await
            .assert_status(401);
        assert_eq!(part.header("hx-redirect"), Some("/login?next=/%3Fa%3D1"));
        let program = app.get("/account").await.assert_status(401);
        assert!(program.header("www-authenticate").is_some());
    }

    #[scafra::test]
    async fn the_audit_log_has_what_happened(app: TestApp) {
        let ada = signed_in(&app).await;
        let wrong = [("name", "ada"), ("password", "wrong horse")];
        app.post("/login").form(&wrong).await.assert_status(401);
        ada.post("/logout").await.assert_status(204);
        app.as_user("bob").get("/account").await.assert_status(403);
        let auditor = app.as_user("eve").with_roles(["auditor"]);
        let mut events = auditor.get("/audit").await.json::<Vec<String>>();
        events.sort();
        assert_eq!(
            events,
            [
                "access_denied bob GET /account",
                "login ada POST /login",
                "login_failed ada ",
                "logout ada POST /logout",
            ]
        );
    }
}
