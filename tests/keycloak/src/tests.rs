use scafra::test::TestApp;
use scafra_security_oidc::DEV_PASSWORD;

/// Types the password at Keycloak. Answers with the address that the browser
/// is sent back to.
async fn sign_in(keycloak: &reqwest::Client, address: &str, user: &str) -> String {
    let page = keycloak.get(address).send().await.expect("the login page");
    let page = page.text().await.expect("the login page");
    let action = page
        .split("action=\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("a form")
        .replace("&amp;", "&");
    let answer = keycloak
        .post(action)
        .form(&[("username", user), ("password", DEV_PASSWORD)])
        .send()
        .await
        .expect("an answer");
    location(&answer)
}

fn location(answer: &reqwest::Response) -> String {
    let location = answer.headers().get("location");
    let location = location.and_then(|value| value.to_str().ok());
    location
        .unwrap_or_else(|| panic!("no redirect but {}", answer.status()))
        .to_owned()
}

fn browser() -> reqwest::Client {
    reqwest::Client::builder()
        .cookie_store(true)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("a client")
}

fn own(address: &str) -> &str {
    let path = address.strip_prefix("http://shop.localhost");
    path.unwrap_or_else(|| panic!("the browser was sent to {address}"))
}

#[scafra::test]
async fn a_user_signs_in_and_out(app: TestApp) {
    let (shop, keycloak) = (app.browser(), browser());
    let page = shop.get("/orders").await.assert_status(303);
    assert_eq!(page.header("location"), Some("/login/oidc?next=/orders"));
    let begin = shop
        .get("/login/oidc?next=/orders")
        .await
        .assert_status(303);
    let address = begin.header("location").expect("the provider").to_owned();
    for part in [
        "code_challenge_method=S256",
        "nonce=",
        "state=",
        "response_type=code",
    ] {
        assert!(address.contains(part), "{address}");
    }
    let back = sign_in(&keycloak, &address, "ada").await;
    let done = shop.get(own(&back)).await.assert_status(303);
    assert_eq!(done.header("location"), Some("/orders"));
    assert_eq!(shop.get("/orders").await.text(), "orders for ada");
    // The address can be used once.
    shop.get(own(&back)).await.assert_status(400);
    shop.get("/orders").await.assert_status(200);

    let end = shop.post("/logout/oidc").await.assert_status(303);
    let end = end.header("location").expect("the provider").to_owned();
    let ended = keycloak.get(&end).send().await.expect("an answer");
    assert_eq!(location(&ended), "http://shop.localhost/");
    shop.get("/orders").await.assert_status(303);
    // Keycloak asks for the password again.
    let begin = shop.get("/login/oidc").await.assert_status(303);
    let address = begin.header("location").expect("the provider");
    let page = keycloak.get(address).send().await.expect("the login page");
    assert_eq!(page.status(), 200);
}

#[scafra::test]
async fn roles_come_from_the_provider(app: TestApp) {
    let shop = app.browser();
    let begin = shop.get("/login/oidc").await.assert_status(303);
    let address = begin.header("location").expect("the provider");
    let back = sign_in(&browser(), address, "bob").await;
    let done = shop.get(own(&back)).await.assert_status(303);
    assert_eq!(done.header("location"), Some("/"));
    shop.get("/orders").await.assert_status(403);
}

#[scafra::test]
async fn a_login_belongs_to_one_browser(app: TestApp) {
    let (ada, eve) = (app.browser(), app.browser());
    let begin = eve.get("/login/oidc").await.assert_status(303);
    let address = begin.header("location").expect("the provider");
    let back = sign_in(&browser(), address, "bob").await;
    // Eve gives Ada the link, to have Ada work in Bob's account.
    ada.get(own(&back)).await.assert_status(400);
    // Changing the state does not help.
    ada.get("/login/oidc").await.assert_status(303);
    ada.get(own(&back)).await.assert_status(400);
    ada.get("/login/oidc/callback?error=access_denied&state=x")
        .await
        .assert_status(400);
}

// The browser comes back from the provider, another site, and a strict cookie
// would stay behind.
#[scafra::test(config("security.session.same_site" = "strict"))]
#[should_panic(expected = "set `security.session.same_site: lax`")]
async fn a_strict_session_cookie_does_not_start(app: TestApp) {
    drop(app);
}

fn state(address: &str) -> &str {
    let state = address.split("state=").nth(1).expect("a state");
    state.split('&').next().unwrap_or(state)
}

#[scafra::test]
async fn old_tabs_and_a_cancelled_login_let_nobody_in(app: TestApp) {
    let shop = app.browser();
    let begin = shop.get("/login/oidc").await.assert_status(303);
    let first = begin.header("location").expect("the provider").to_owned();
    // A browser keeps five logins that have begun. The first one is forgotten.
    let mut last = String::new();
    for _ in 0..5 {
        let begin = shop.get("/login/oidc").await.assert_status(303);
        last = begin.header("location").expect("the provider").to_owned();
    }
    let back = sign_in(&browser(), &first, "ada").await;
    shop.get(own(&back)).await.assert_status(400);
    shop.get("/orders").await.assert_status(303);

    // The user pressed cancel at the provider, which sends the right state.
    let cancelled = format!(
        "/login/oidc/callback?error=access_denied&state={}",
        state(&last)
    );
    shop.get(&cancelled).await.assert_status(400);
    shop.get("/orders").await.assert_status(303);
}

// The provider does not send the claim that names the user: nobody comes in.
#[scafra::test(config("oidc.name_claim" = "no_such_claim"))]
async fn a_user_without_a_name_does_not_come_in(app: TestApp) {
    let shop = app.browser();
    let begin = shop.get("/login/oidc").await.assert_status(303);
    let address = begin.header("location").expect("the provider");
    let back = sign_in(&browser(), address, "ada").await;
    shop.get(own(&back)).await.assert_status(500);
    shop.get("/orders").await.assert_status(303);
}

#[scafra::test]
async fn a_logout_without_a_login_stays_here(app: TestApp) {
    let end = app.browser().post("/logout/oidc").await.assert_status(303);
    let address = end.header("location").expect("somewhere");
    assert!(!address.contains("realms"), "{address}");
}
