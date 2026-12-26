//! Keys for programs and for people.

use std::time::Duration;

use scafra::prelude::*;
use scafra_keys::{
    passkeys::{Answer, Challenge},
    ApiKey, ApiKeys, NewApiKey, NewKey, Passkey, Passkeys,
};
use scafra_session::Session;

#[post("/keys")]
#[roles("member")]
async fn new_key(keys: ApiKeys, user: CurrentUser) -> Result<Json<NewApiKey>> {
    let key = NewKey::for_user(&user)?.named("build server");
    let key = key.with_scopes(["orders:read"]);
    let key = key.expires_in(Duration::from_secs(3600));
    Ok(Json(keys.create(key).await?))
}

#[get("/keys")]
#[authenticated]
async fn my_keys(keys: ApiKeys, user: CurrentUser) -> Result<Json<Vec<ApiKey>>> {
    let name = user.name().unwrap_or_default();
    Ok(Json(keys.of(name).await?))
}

#[delete("/keys/{id}")]
#[authenticated]
async fn revoke(keys: ApiKeys, user: CurrentUser, Path(id): Path<String>) -> Result<NoContent> {
    keys.revoke(user.name().unwrap_or_default(), &id).await?;
    Ok(NoContent)
}

#[get("/reports")]
#[scopes("orders:read")]
async fn reports(user: CurrentUser) -> String {
    user.name().unwrap_or_default().to_owned()
}

#[get("/payouts")]
#[scopes("payouts:write")]
async fn payouts() -> &'static str {
    "paid"
}

#[post("/account/passkeys/begin")]
#[authenticated]
async fn begin(passkeys: Passkeys, user: CurrentUser) -> Result<Json<Challenge>> {
    Ok(Json(passkeys.begin_registration(&user).await?))
}

#[post("/account/passkeys")]
#[authenticated]
async fn add(
    passkeys: Passkeys,
    user: CurrentUser,
    Json(answer): Json<Answer>,
) -> Result<Json<Passkey>> {
    let passkey = passkeys.finish_registration(&user, "My phone", answer);
    Ok(Json(passkey.await?))
}

#[get("/account/passkeys")]
#[authenticated]
async fn my_passkeys(passkeys: Passkeys, user: CurrentUser) -> Result<Json<Vec<Passkey>>> {
    let name = user.name().unwrap_or_default();
    Ok(Json(passkeys.of(name).await?))
}

#[delete("/account/passkeys/{id}")]
#[authenticated]
async fn remove_passkey(
    passkeys: Passkeys,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<NoContent> {
    let name = user.name().unwrap_or_default();
    passkeys.remove(name, &id).await?;
    Ok(NoContent)
}

#[post("/login/passkey/begin")]
#[public]
async fn begin_login(passkeys: Passkeys) -> Result<Json<Challenge>> {
    Ok(Json(passkeys.begin_login().await?))
}

#[post("/login/passkey")]
#[public]
async fn login(
    passkeys: Passkeys,
    session: Session,
    Json(answer): Json<Answer>,
) -> Result<NoContent> {
    let user = passkeys.finish_login(answer).await?;
    session.login(CurrentUser::new(user))?;
    Ok(NoContent)
}

#[get("/me")]
#[authenticated]
async fn me(user: CurrentUser) -> String {
    user.name().unwrap_or_default().to_owned()
}

#[cfg(test)]
mod tests {
    use scafra::test::{TestApp, TestResponse};
    use serde_json::{json, Value};
    use webauthn_authenticator_rs::{
        prelude::Url, softpasskey::SoftPasskey, AuthenticatorBackend, WebauthnAuthenticator,
    };

    use super::*;

    const KEY: &str = "X-Api-Key";

    #[scafra::test]
    async fn a_key_does_what_its_scopes_say_until_it_ends(app: TestApp) {
        let ada = app.as_user("ada").with_roles(["member"]);
        let made = ada.post("/keys").await.assert_status(200);
        let made: Value = made.json();
        let secret = made["secret"].as_str().expect("a secret").to_owned();
        assert!(secret.starts_with("shop_") && secret.len() == 48);

        let call = |path: &str, key: &str| app.get(path).header(KEY, key);
        let report = call("/reports", &secret).await.assert_status(200);
        assert_eq!(report.text(), "ada");
        // Only its scopes, and no roles.
        call("/payouts", &secret).await.assert_status(403);
        let another = app.post("/keys").header(KEY, &secret).await;
        another.assert_status(403);
        for wrong in ["", "shop_", "other", &secret[..47], &secret.to_uppercase()] {
            call("/reports", wrong).await.assert_status(401);
        }

        // The secret is never shown again.
        let list = ada.get("/keys").await.assert_status(200);
        assert!(!list.text().contains(&secret[5..]));
        let list: Vec<ApiKey> = list.json();
        assert_eq!((list.len(), &*list[0].name), (1, "build server"));
        assert!(list[0].used.is_some());

        app.advance(Duration::from_secs(3601)).await;
        call("/reports", &secret).await.assert_status(401);
    }

    #[scafra::test]
    async fn only_the_owner_can_end_a_key(app: TestApp) {
        let ada = app.as_user("ada").with_roles(["member"]);
        let made: Value = ada.post("/keys").await.json();
        let secret = made["secret"].as_str().expect("a secret").to_owned();
        let path = format!("/keys/{}", made["id"].as_str().expect("an id"));
        app.as_user("eve").delete(&path).await.assert_status(404);
        let works = app.get("/reports").header(KEY, &secret).await;
        works.assert_status(200);
        ada.delete(&path).await.assert_status(204);
        let ended = app.get("/reports").header(KEY, &secret).await;
        ended.assert_status(401);
    }

    /// A phone. The software for tests cannot keep names itself.
    struct Phone {
        device: SoftPasskey,
        id: Value,
        owner: Value,
    }

    impl Phone {
        fn new() -> Self {
            Self {
                device: SoftPasskey::new(true),
                id: Value::Null,
                owner: Value::Null,
            }
        }

        async fn register(&mut self, app: &TestApp) -> TestResponse {
            let question = app.post("/account/passkeys/begin").await.assert_status(200);
            let mut question: Challenge = question.json();
            let options = &mut question.options;
            let device = &mut options["authenticatorSelection"];
            assert_eq!(device["residentKey"], "required");
            assert_eq!(device["userVerification"], "required");
            device["requireResidentKey"] = false.into();
            self.owner = options["user"]["id"].clone();
            let made = self.device.do_registration(
                Url::parse("http://localhost:8080").expect("an address"),
                serde_json::from_value(json!({ "publicKey": options })).expect("options"),
            );
            let made = serde_json::to_value(made.expect("a passkey")).expect("JSON");
            self.id = made["rawId"].clone();
            let answer = json!({ "ceremony": question.ceremony, "credential": made });
            app.post("/account/passkeys").json(&answer).await
        }

        async fn answer(&mut self, app: &TestApp, page: &str) -> Value {
            let question = app.post("/login/passkey/begin").await.assert_status(200);
            let mut question: Challenge = question.json();
            question.options["allowCredentials"] = json!([{ "type": "public-key", "id": self.id }]);
            // A browser would not ask the device for another page. This does.
            let made = self.device.perform_auth(
                Url::parse(page).expect("an address"),
                serde_json::from_value(question.options).expect("options"),
                60_000,
            );
            let mut made = serde_json::to_value(made.expect("an answer")).expect("JSON");
            made["response"]["userHandle"] = self.owner.clone();
            json!({ "ceremony": question.ceremony, "credential": made })
        }
    }

    const PAGE: &str = "http://localhost:8080";

    #[scafra::test]
    async fn a_passkey_signs_in_without_a_name_or_a_password(app: TestApp) {
        let ada = app.as_user("ada");
        let mut phone = Phone::new();
        phone.register(&ada).await.assert_status(200);

        let browser = app.browser();
        let answer = phone.answer(&browser, PAGE).await;
        let login = |answer: Value| browser.post("/login/passkey").json(&answer);
        let done = login(answer.clone())
            .header("Origin", "http://localhost")
            .await;
        done.assert_status(204);
        assert_eq!(browser.get("/me").await.text(), "ada");

        // An answer works once.
        let again = app.post("/login/passkey").json(&answer).await;
        again.assert_status(401);

        let list: Vec<Passkey> = ada.get("/account/passkeys").await.json();
        assert_eq!((list.len(), &*list[0].name), (1, "My phone"));
        assert!(list[0].used.is_some());
        let path = format!("/account/passkeys/{}", list[0].id);
        app.as_user("eve").delete(&path).await.assert_status(404);
        ada.delete(&path).await.assert_status(204);
        let answer = phone.answer(&app, PAGE).await;
        let gone = app.post("/login/passkey").json(&answer).await;
        gone.assert_status(401);
    }

    #[scafra::test]
    async fn a_passkey_is_refused_when_anything_is_wrong(app: TestApp) {
        let mut phone = Phone::new();
        phone.register(&app.as_user("ada")).await.assert_status(200);
        let refused = |answer: Value| {
            let request = app.post("/login/passkey").json(&answer);
            async { request.await.assert_status(401) }
        };
        // Another page asked for it.
        refused(phone.answer(&app, "http://localhost.evil.example").await).await;
        // Another user's number.
        let mut answer = phone.answer(&app, PAGE).await;
        answer["credential"]["response"]["userHandle"] = json!("AAAAAAAAAAAAAAAAAAAAAA");
        refused(answer).await;
        // The answer to another question.
        let mut answer = phone.answer(&app, PAGE).await;
        answer["ceremony"] = phone.answer(&app, PAGE).await["ceremony"].clone();
        refused(answer).await;
        // Signed with something else.
        let mut answer = phone.answer(&app, PAGE).await;
        let other = phone.answer(&app, PAGE).await;
        answer["credential"]["response"]["signature"] =
            other["credential"]["response"]["signature"].clone();
        refused(answer).await;
        refused(json!({ "ceremony": "x", "credential": {} })).await;
        // Too late.
        let answer = phone.answer(&app, PAGE).await;
        app.advance(Duration::from_secs(301)).await;
        refused(answer).await;
        // A question to one user is not for another.
        let ada = app.as_user("ada");
        let question: Challenge = ada.post("/account/passkeys/begin").await.json();
        let answer = json!({ "ceremony": question.ceremony, "credential": {} });
        let eve = app.as_user("eve");
        let taken = eve.post("/account/passkeys").json(&answer).await;
        taken.assert_status(401);
    }
}
