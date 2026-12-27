//! Flags: in the configuration, changed by people, and from another service.

use scafra::prelude::*;
use scafra_flags::Flags;

// [flags]
scafra_flags::flags! {
    /// The new page for paying.
    pub NEW_CHECKOUT: bool = false;
    /// How many items a cart can have.
    pub MOST_ITEMS: i64 = 100;
    /// The text on the button.
    pub BUY_BUTTON: &str = "Buy";
}

#[get("/checkout")]
#[public]
async fn checkout(flags: Flags) -> String {
    let page = if flags.is_on(&NEW_CHECKOUT) {
        "new"
    } else {
        "old"
    };
    let (most, button) = (flags.get(&MOST_ITEMS), flags.get(&BUY_BUTTON));
    format!("{page} {most} {button}")
}
// [/flags]

#[cfg(test)]
mod tests {
    use scafra_flags::{Audience, FlagError, FlagSource, Reason, Rule};
    use serde_json::{json, Value};

    use super::*;

    #[scafra::test]
    async fn a_rule_decides_until_somebody_changes_it(app: TestApp, flags: Flags, database: Db) {
        let staff = CurrentUser::new("ada").with_roles(["staff"]);
        assert_eq!(app.get("/checkout").await.text(), "old 7 Buy");
        let page = app
            .as_user("ada")
            .with_roles(["staff"])
            .get("/checkout")
            .await;
        assert_eq!(page.text(), "new 7 Buy");
        let why = flags.details(&NEW_CHECKOUT, &Audience::of(&staff));
        assert_eq!((why.value, why.reason), (true, Reason::TargetingMatch));

        flags.set(&NEW_CHECKOUT, Rule::on()).await.expect("saved");
        flags
            .set(&BUY_BUTTON, Rule::value("Get it"))
            .await
            .expect("saved");
        flags
            .set(&BUY_BUTTON, Rule::value("Order"))
            .await
            .expect("saved");
        assert_eq!(app.get("/checkout").await.text(), "new 7 Order");
        let rows = database.statement("select rule_text from scafra_flags order by name");
        let rows = rows.fetch_all().await.expect("the table");
        assert_eq!(rows.len(), 2);
        assert_eq!(
            rows[0].text("rule_text").expect("a rule"),
            "{\"value\":\"Order\"}"
        );

        flags.reset(&NEW_CHECKOUT).await.expect("removed");
        assert_eq!(app.get("/checkout").await.text(), "old 7 Order");
    }

    #[scafra::test]
    async fn rules_that_do_not_fit_are_refused(flags: Flags) {
        for (name, rule) in [
            ("new_checkout", Rule::value("yes")),
            ("most_items", Rule::percent(10.0)),
            ("new_checkout", Rule::percent(101.0)),
            ("buy_button", Rule::split([("a", 60.0), ("b", 60.0)])),
        ] {
            let refused = flags.set_named(name, rule).await;
            assert!(matches!(refused, Err(FlagError::Rule(..))), "{refused:?}");
        }
        let unknown = flags.set_named("new_chekout", Rule::on()).await;
        assert!(matches!(unknown, Err(FlagError::Unknown(_))));
    }

    #[scafra::test]
    async fn people_change_flags_on_the_administration_page(app: TestApp) {
        let eve = app.as_user("eve").with_roles(["admin"]);
        let page = eve.get("/admin/-/flags").await.assert_status(200);
        assert!(
            page.text().contains("How many items a cart can have."),
            "{}",
            page.text()
        );
        let set = |rule: &str| {
            let form = [("name", "new_checkout"), ("rule", rule)];
            eve.post("/admin/-/flags/set").form(&form)
        };
        set("100%").await.assert_status(200);
        assert_eq!(eve.get("/checkout").await.text(), "new 7 Buy");
        let wrong = set("{\"role\": \"x\"}").await.text();
        assert!(wrong.contains("unknown field"), "{wrong}");
        let log = eve.get("/admin/-/audit").await.text();
        assert!(log.contains("flag_changed") && log.contains("eve"), "{log}");
    }

    fn service() -> Arc<dyn FlagSource> {
        Arc::new(Service)
    }

    struct Service;

    impl FlagSource for Service {
        fn resolve(&self, flag: &str, _audience: &Audience) -> Option<(Value, Reason)> {
            match flag {
                "new_checkout" => Some((json!(true), Reason::Split)),
                "most_items" => Some((json!("many"), Reason::Static)),
                _ => None,
            }
        }
    }

    #[scafra::test(replace(service))]
    async fn another_service_can_answer(app: TestApp, flags: Flags) {
        assert_eq!(app.get("/checkout").await.text(), "new 100 Buy");
        let wrong = flags.details(&MOST_ITEMS, &Audience::anyone());
        assert_eq!(wrong.reason, Reason::Error);
        assert!(matches!(
            flags.set(&NEW_CHECKOUT, Rule::on()).await,
            Err(FlagError::Elsewhere)
        ));
    }
}
