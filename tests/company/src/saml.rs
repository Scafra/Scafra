//! Keycloak is started in a container.

use scafra::test::TestApp;
use scafra_security_saml::DEV_PASSWORD;

/// Types the password at Keycloak. Answers with what the page that Keycloak
/// shows then would send to the application.
async fn sign_in(address: &str, user: &str) -> String {
    let keycloak = reqwest::Client::builder().cookie_store(true).build();
    let keycloak = keycloak.expect("a client");
    let page = keycloak.get(address).send().await.expect("the login page");
    let page = page.text().await.expect("the login page");
    let action = between(&page, "action=\"", "\"").replace("&amp;", "&");
    let answer = keycloak
        .post(action)
        .form(&[("username", user), ("password", DEV_PASSWORD)])
        .send()
        .await
        .expect("an answer");
    let answer = answer.text().await.expect("an answer");
    let target = between(&answer, "action=\"", "\"");
    assert_eq!(target, "http://shop.localhost/login/saml/callback");
    between(&answer, "name=\"SAMLResponse\" value=\"", "\"").to_owned()
}

fn between<'a>(text: &'a str, begin: &str, end: &str) -> &'a str {
    let rest = text.split_once(begin).map(|(_, rest)| rest);
    let found = rest.and_then(|rest| rest.split_once(end));
    found.unwrap_or_else(|| panic!("no {begin} in {text}")).0
}

async fn begin(browser: &TestApp, next: &str) -> String {
    let begin = browser.get(&format!("/login/saml?next={next}")).await;
    let begin = begin.assert_status(303);
    begin.header("location").expect("the provider").to_owned()
}

#[scafra::test]
async fn a_user_signs_in_at_the_provider(app: TestApp) {
    let browser = app.browser();
    let answer = sign_in(&begin(&browser, "/orders").await, "ada").await;

    // The provider is another site, and the browser may have a session.
    let page = browser
        .post("/login/saml/callback")
        .header("sec-fetch-site", "cross-site")
        .form(&[("SAMLResponse", answer.as_str())])
        .await
        .assert_status(200);
    let sent = between(&page.text(), "name=\"SAMLResponse\" value=\"", "\"").to_owned();
    assert_eq!(sent, answer);
    let script = browser
        .get("/login/saml/continue.js")
        .await
        .assert_status(200);
    assert!(script
        .header("content-type")
        .is_some_and(|kind| kind.contains("javascript")));

    let complete = || {
        browser
            .post("/login/saml/complete")
            .form(&[("SAMLResponse", sent.as_str())])
    };
    let done = complete().await.assert_status(303);
    assert_eq!(done.header("location"), Some("/orders"));
    assert_eq!(browser.get("/orders").await.text(), "orders for ada");
    // It can be used once.
    complete().await.assert_status(400);
}

#[scafra::test]
async fn roles_are_those_in_the_settings(app: TestApp) {
    let browser = app.browser();
    let answer = sign_in(&begin(&browser, "https://evil.example").await, "bob").await;
    let form = [("SAMLResponse", answer.as_str())];
    let done = browser
        .post("/login/saml/complete")
        .form(&form)
        .await
        .assert_status(303);
    assert_eq!(done.header("location"), Some("/"));
    // The provider says `clerk`, but another group gives that role here.
    browser.get("/orders").await.assert_status(403);
}

#[scafra::test]
async fn an_answer_belongs_to_one_browser(app: TestApp) {
    let (ada, eve) = (app.browser(), app.browser());
    let answer = sign_in(&begin(&eve, "/").await, "bob").await;
    begin(&ada, "/").await;
    let form = [("SAMLResponse", answer.as_str())];
    ada.post("/login/saml/complete")
        .form(&form)
        .await
        .assert_status(400);
    // Another page cannot send it either.
    let foreign = eve
        .post("/login/saml/complete")
        .header("sec-fetch-site", "cross-site");
    foreign.form(&form).await.assert_status(403);
    for wrong in ["", "%%%", "PGEvPg=="] {
        let form = [("SAMLResponse", wrong)];
        eve.post("/login/saml/complete")
            .form(&form)
            .await
            .assert_status(400);
    }
    eve.post("/login/saml/complete")
        .form(&form)
        .await
        .assert_status(303);
}

#[scafra::test]
async fn the_provider_can_read_what_this_application_is(app: TestApp) {
    let metadata = app.get("/login/saml/metadata").await.assert_status(200);
    assert!(metadata
        .text()
        .contains("Location=\"http://shop.localhost/login/saml/callback\""));
}
