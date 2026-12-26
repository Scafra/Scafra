//! `scafra asyncapi export` reads what this prints.

use std::process::Command;

use serde_json::{json, Value};

#[test]
fn the_topics_are_described_without_a_broker_or_a_database() {
    let output = Command::new(env!("CARGO_BIN_EXE_messages"))
        .arg("scafra:describe")
        .env("SCAFRA_DEV_RELOAD", "false")
        .env("SCAFRA_MESSAGING_PREFIX", "test.")
        .output()
        .unwrap();
    let description: Value = serde_json::from_slice(&output.stdout).unwrap();
    let document = &description["documents"]["asyncapi"];
    let channel = &document["channels"]["orders.placed"];
    assert_eq!(channel["address"], "test.orders.placed");
    let message = &document["components"]["messages"]["OrderPlaced"];
    assert_eq!(message["summary"], "Somebody ordered something");
    assert_eq!(
        document["components"]["schemas"]["OrderPlaced"]["required"],
        json!(["id", "item", "amount"])
    );
    let reserve = &document["operations"]["reserve"];
    assert_eq!(reserve["action"], "receive");
    assert_eq!(reserve["x-consumer-group"], "test.messages.reserve");
}
