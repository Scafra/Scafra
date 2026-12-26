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
