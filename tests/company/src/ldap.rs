//! OpenLDAP is started in a container.

use scafra::prelude::*;
use scafra_security_ldap::{Ldap, DEV_PASSWORD};

#[scafra::test]
async fn a_user_of_the_directory_signs_in(app: TestApp) {
    let browser = app.browser();
    let page = browser.get("/orders").await.assert_status(303);
    assert_eq!(page.header("location"), Some("/login/ldap?next=/orders"));
    let page = browser
        .get("/login/ldap?next=/orders")
        .await
        .assert_status(200);
    assert!(page.text().contains("value=\"/orders\""), "{}", page.text());

    let login = |name: &str, password: &str, next: &str| {
        let form = [("name", name), ("password", password), ("next", next)];
        browser.post("/login/ldap").form(&form)
    };
    let wrong = login("ada", "guess", "/orders")
        .await
        .assert_status(401)
        .text();
    assert!(
        wrong.contains("not right") && !wrong.contains("guess"),
        "{wrong}"
    );
    browser.get("/orders").await.assert_status(303);

    let done = login("ada", DEV_PASSWORD, "https://evil.example")
        .await
        .assert_status(303);
    assert_eq!(done.header("location"), Some("/"));
    assert_eq!(browser.get("/orders").await.text(), "orders for ada");
}

#[scafra::test]
async fn groups_give_roles_and_names_cannot_cheat(ldap: Ldap) {
    let ada = ldap
        .check("ada", DEV_PASSWORD)
        .await
        .expect("an answer")
        .expect("ada");
    assert_eq!(ada.roles, ["admin", "clerk"]);
    assert_eq!(ada.groups.len(), 2);
    assert_eq!(ada.attribute("Mail"), Some("ada@example.com"));

    let bo = ldap.check("bo, (the *second)", DEV_PASSWORD).await;
    let bo = bo.expect("an answer").expect("bo");
    assert_eq!((bo.name.as_str(), bo.roles.len()), ("bo, (the *second)", 1));
    let eve = ldap
        .check("eve", DEV_PASSWORD)
        .await
        .expect("an answer")
        .expect("eve");
    assert!(eve.roles.is_empty());

    for (name, password) in [
        ("*", DEV_PASSWORD),
        ("ad*", DEV_PASSWORD),
        ("ada)(uid=*", DEV_PASSWORD),
        ("nobody", DEV_PASSWORD),
        ("ada", ""),
        ("", ""),
        ("ada", "password "),
    ] {
        let person = ldap.check(name, password).await.expect("an answer");
        assert_eq!(person, None, "{name} {password}");
    }
}

#[scafra::test(config("ldap.urls" = "[\"ldap://127.0.0.1:1\"]", "ldap.base" = "dc=example,dc=com"))]
async fn a_directory_that_is_gone_is_said_without_details(app: TestApp) {
    let form = [("name", "ada"), ("password", "password")];
    let answer = app
        .browser()
        .post("/login/ldap")
        .form(&form)
        .await
        .assert_status(502);
    assert!(answer.text().contains("login_unavailable"));
    assert!(!answer.text().contains("127.0.0.1"), "{}", answer.text());
}

/// Needs a domain controller for `ad.example.com` on this computer, which
/// `scripts/check-active-directory.sh` makes with Samba.
#[scafra::test(config(
    "ldap.kind" = "active_directory",
    "ldap.urls" = "[\"ldaps://127.0.0.1:1\", \"ldaps://vm.ad.example.com\"]",
    "ldap.ca_file" = "/tmp/scafra-ad/ca.pem",
    "ldap.base" = "dc=ad,dc=example,dc=com",
    "ldap.bind_dn" = "shop@ad.example.com",
    "ldap.bind_password" = "Serv1ce!pass",
    "ldap.roles.clerk" = "[\"shop STAFF\"]",
    "ldap.roles.boss" = "[\"Domain Admins\"]"
))]
#[ignore = "needs a domain controller"]
async fn a_domain_controller_accepts_its_users(ldap: Ldap) {
    // The first server does not answer, so the second one is asked.
    for name in ["ada", "ADA", "ada@ad.example.com"] {
        let ada = ldap.check(name, "P4ss!word æ").await.expect("an answer");
        let ada = ada.expect("ada");
        assert_eq!(ada.name, "ada");
        // Through a group in the group.
        assert_eq!(ada.roles, ["clerk"]);
        assert_eq!(ada.attribute("mail"), Some("ada@example.com"));
    }
    for (name, password) in [
        ("ada", "P4ss!word"),
        ("ada", ""),
        // Turned off, with the right password.
        ("old", "P4ss!word"),
        ("a*", "P4ss!word æ"),
    ] {
        let person = ldap.check(name, password).await.expect("an answer");
        assert_eq!(person, None, "{name}");
    }
}
