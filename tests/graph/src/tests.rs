use std::{
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

use scafra::{prelude::*, test::TestApp};
use serde_json::{json, Value};

use crate::{
    __scafra_graph::EXPLANATION,
    components::{Clock, Mailer, CREATED},
    resources::CLOSED,
};

#[scafra::test]
async fn a_list_holds_every_implementation_in_order(app: TestApp) {
    let methods: Vec<String> = app.get("/payments").await.json();
    let mut expected = vec!["card", "points", "invoice"];
    // `Invoice` is implemented by a macro, which the graph cannot see.
    expected.retain(|name| *name != "invoice");
    if !cfg!(feature = "loyalty") {
        expected.retain(|name| *name != "points");
    }
    if cfg!(feature = "gift-cards") {
        expected.insert(0, "gift card");
    }
    assert_eq!(methods, expected);
}

#[scafra::test(config("payments.cash" = true))]
async fn the_configuration_adds_to_a_list(app: TestApp) {
    let methods: Vec<String> = app.get("/payments").await.json();
    assert_eq!(methods[0], "cash");
}

#[scafra::test]
async fn a_generic_component_exists_once_for_each_type(app: TestApp) {
    let sizes: (usize, usize, usize) = app.get("/sizes").await.json();
    assert_eq!(sizes, (2, 1, 8));
}

#[scafra::test]
async fn the_configuration_selects_an_implementation(app: TestApp) {
    assert_eq!(
        app.get("/mail").await.json::<Value>(),
        json!({"kind": "console", "reports": true})
    );
}

#[scafra::test(config("mail.kind" = "smtp", "reports.enabled" = false))]
async fn another_configuration_selects_another(app: TestApp) {
    assert_eq!(
        app.get("/mail").await.json::<Value>(),
        json!({"kind": "smtp", "reports": false})
    );
}

#[scafra::test(config("mail.kind" = "none"))]
async fn the_default_is_used_when_no_condition_is_met(app: TestApp) {
    assert_eq!(app.get("/mail").await.json::<Value>()["kind"], "discard");
}

struct Fake;
impl Mailer for Fake {
    fn kind(&self) -> &'static str {
        "fake"
    }
}
fn fake() -> Arc<dyn Mailer> {
    Arc::new(Fake)
}

#[scafra::test(replace(fake))]
async fn a_replacement_wins_over_every_condition(app: TestApp) {
    assert_eq!(app.get("/mail").await.json::<Value>()["kind"], "fake");
}

#[scafra::test]
async fn a_transient_component_is_new_in_each_place(app: TestApp) {
    assert!(app.get("/pair").await.json::<bool>());
}

#[scafra::test]
async fn a_lazy_component_is_created_once_at_first_use(app: TestApp) {
    let before = CREATED.load(Ordering::SeqCst);
    let first: u32 = app.get("/render").await.json();
    let second: u32 = app.get("/render").await.json();
    assert_eq!((first, second), (before + 1, before + 1));
}

#[scafra::test]
async fn one_request_shares_a_request_scoped_component(app: TestApp) {
    let ask = |name: &'static str| app.get("/tenant").header("x-tenant", name);
    let first = ask("north").await.json::<Value>();
    assert_eq!(
        first["greeting"],
        format!("north {}", first["number"]),
        "the tenant is created once: {first}"
    );
    let second = ask("south").await.json::<Value>();
    assert_ne!(first["number"], second["number"]);
    app.get("/tenant").await.assert_status(400);
}

#[test]
fn independent_resources_start_at_the_same_time() {
    let start = Instant::now();
    let context = scafra::test::context(env!("CARGO_MANIFEST_DIR"), vec![]);
    scafra::test::block_on(async {
        let graph = crate::__scafra_graph::compose_async_in(
            &context,
            crate::__scafra_graph::Overrides::default(),
            ShutdownPolicy::default(),
        )
        .await
        .unwrap();
        assert!(start.elapsed() < Duration::from_millis(350));
        scafra::AsyncResourceSet::shutdown(
            &graph.into_resources(),
            ShutdownReason::ApplicationRequest,
            ShutdownPolicy::default(),
        )
        .await
        .unwrap();
    });
}

#[test]
fn a_failed_start_closes_what_started_at_the_same_time() {
    let context = scafra::test::context(env!("CARGO_MANIFEST_DIR"), vec![]);
    let (error, closed) = scafra::test::block_on(CLOSED.scope(Default::default(), async {
        let error = crate::__scafra_graph::compose_async_in(
            &context,
            crate::__scafra_graph::Overrides::default(),
            ShutdownPolicy::default(),
        )
        .await
        .err()
        .expect("the queue is down");
        (error, CLOSED.with(|closed| closed.lock().unwrap().clone()))
    }));
    assert_eq!(closed, ["search"]);
    assert!(format!("{error:?}").contains("queue"), "{error:?}");
}

#[test]
fn unused_components_are_left_out_with_a_reason() {
    let find = |name: &str| {
        EXPLANATION
            .left_out
            .iter()
            .find(|(provider, _)| provider.contains(name))
            .map(|(_, reason)| *reason)
    };
    assert_eq!(find("Forgotten"), Some("no component uses it"));
    assert!(find("Clock").is_none());
    let outbox = EXPLANATION
        .components
        .iter()
        .find(|component| component.output == "Outbox")
        .unwrap();
    assert_eq!(
        outbox.dependencies[0].reason,
        "the configuration decides: Console when `mail.kind = console`, Smtp when `mail.kind = smtp`, and Discard otherwise"
    );
}

#[test]
fn two_met_conditions_are_an_error_at_startup() {
    let error = scafra::core::__private::check_choice(
        "dyn Mailer",
        &[("Smtp", "a", true), ("Console", "b", true)],
        true,
    )
    .unwrap_err();
    assert!(error.to_string().contains("more than one `dyn Mailer`"));
    let _ = std::any::type_name::<Clock>();
}
