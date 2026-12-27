//! Answers in the language of the reader.

use scafra::prelude::*;
use scafra_languages::{LanguageError, Languages, Value, Words};
use scafra_views::Submitted;
use serde::Deserialize;

#[provides]
pub fn languages() -> Result<Languages, LanguageError> {
    Languages::new([
        ("en", include_str!("../locales/en.ftl")),
        ("da", include_str!("../locales/da.ftl")),
    ])
}

#[get("/baskets/{count}")]
#[public]
async fn basket(words: Words, Path(count): Path<u32>) -> String {
    words.text(
        "basket",
        [("name", Value::from("Ada")), ("count", count.into())],
    )
}

#[derive(Deserialize, Validate, Schema)]
struct NewOrder {
    #[validate(length(min = 1))]
    name: String,
    #[validate(range(min = 1, max = 1500))]
    amount: i64,
}

#[post("/orders")]
#[public]
async fn order(Valid(order): Valid<Json<NewOrder>>) -> Result<String> {
    if order.amount == 13 {
        return Err(Problem::new(409, "order_closed").into());
    }
    Ok(order.name.clone())
}

#[post("/orders/form")]
#[public]
async fn order_form(form: Submitted<NewOrder>) -> String {
    let errors = form.errors().0.iter();
    errors
        .map(|error| format!("{} {}\n", error.field, error.message))
        .collect()
}

#[get("/orders/plain")]
#[public]
async fn plain() -> &'static str {
    "the same for everybody"
}

#[cfg(test)]
mod tests {
    use scafra::test::TestApp;
    use serde_json::{json, Value};

    #[scafra::test]
    async fn a_page_is_in_the_language_of_the_browser(app: TestApp) {
        for (accept, text, language) in [
            ("da-DK,da;q=0.9,en;q=0.8", "Ada har 1.200 ting", "da"),
            ("fr", "Ada has 1,200 things", "en"),
        ] {
            let page = app
                .get("/baskets/1200")
                .header("accept-language", accept)
                .await;
            assert_eq!(page.text(), text);
            assert_eq!(page.header("content-language"), Some(language));
            let vary = page
                .headers
                .get_all("vary")
                .iter()
                .filter_map(|value| value.to_str().ok());
            assert!(vary.into_iter().any(|value| value == "accept-language"));
        }
        let one = app.get("/baskets/1").header("accept-language", "da").await;
        assert_eq!(one.text(), "Ada har én ting");
        // The user has chosen.
        let page = app.get("/baskets/2").header("accept-language", "en");
        let page = page.header("cookie", "a=b; language=da").await;
        assert_eq!(page.text(), "Ada har 2 ting");
        // What is the same for everybody can be kept by every cache.
        let plain = app
            .get("/orders/plain")
            .header("accept-language", "da")
            .await;
        assert_eq!(plain.header("content-language"), None);
    }

    #[scafra::test]
    async fn errors_are_translated_and_their_codes_are_not(app: TestApp) {
        let send = |body: Value| {
            app.post("/orders")
                .header("accept-language", "da")
                .json(&body)
        };
        let closed = send(json!({"name": "Ada", "amount": 13}))
            .await
            .assert_status(409);
        let closed = closed.json::<Value>();
        assert_eq!(closed["title"], "Ordren er lukket");
        assert_eq!(closed["detail"], "Lav en ny i stedet.");
        assert_eq!(closed["code"], "order_closed");

        let wrong = send(json!({"name": "", "amount": 0}))
            .await
            .assert_status(400);
        let wrong = wrong.json::<Value>();
        assert_eq!(wrong["title"], "Nogle felter er ikke gyldige");
        assert_eq!(wrong["errors"][0]["message"], "må ikke være tom");
        assert_eq!(wrong["errors"][0]["code"], "length");
        assert_eq!(wrong["errors"][1]["message"], "skal være mellem 1 og 1.500");
        assert!(wrong["errors"][1].get("limits").is_none(), "{wrong}");

        let missing = app
            .get("/baskets/many")
            .header("accept-language", "da")
            .await;
        assert_eq!(missing.header("content-language"), Some("da"));
        let english = app
            .post("/orders")
            .json(&json!({"name": "", "amount": 0}))
            .await;
        assert_eq!(
            english.json::<Value>()["errors"][0]["message"],
            "must not be empty"
        );
    }

    #[scafra::test]
    async fn a_form_has_its_errors_in_the_same_language(app: TestApp) {
        let form = app.post("/orders/form").header("accept-language", "da");
        let answer = form.form(&[("amount", "2000")]).await.assert_status(200);
        assert_eq!(answer.text(), "name skal udfyldes\n");
        let form = app.post("/orders/form").header("accept-language", "da");
        let answer = form.form(&[("name", "Ada"), ("amount", "2000")]).await;
        assert_eq!(answer.text(), "amount skal være mellem 1 og 1.500\n");
    }
}
