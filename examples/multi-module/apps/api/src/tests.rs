use scafra::prelude::*;
use serde_json::json;

use crate::routes::{Customer, Entry, Invoice};

async fn add_customer(office: &TestApp, name: &str) -> Customer {
    let new = json!({"name": name, "hourly_rate_cents": 120_000});
    let answer = office.post("/customers").json(&new).await;
    answer.assert_status(201).json()
}

async fn work(office: &TestApp, customer: i64, day: &str, minutes: i64) -> u16 {
    let new = json!({
        "customer_id": customer, "person": "ada", "day": day, "minutes": minutes, "note": "",
    });
    office.post("/entries").json(&new).await.status.as_u16()
}

#[scafra::test]
async fn hours_become_one_invoice_for_each_customer(app: TestApp) {
    let office = app.with_contract().as_user("office");
    let acme = add_customer(&office, "Acme").await.id;
    let idle = add_customer(&office, "Idle").await.id;
    for (day, minutes) in [("2026-11-01", 60), ("2026-11-30", 31), ("2026-12-01", 500)] {
        assert_eq!(work(&office, acme, day, minutes).await, 201);
    }
    assert_eq!(work(&office, idle, "2026-10-31", 60).await, 201);

    let invoices: Vec<Invoice> = office.post("/invoices/2026-11").await.json();
    assert_eq!(invoices.len(), 1);
    // 91 minutes are rounded up to 105, at 1,200 kr. an hour.
    let invoice = &invoices[0];
    assert_eq!(
        (invoice.customer_id, invoice.minutes, invoice.amount_cents),
        (acme, 105, 210_000)
    );
    let again: Vec<Invoice> = office.post("/invoices/2026-11").await.json();
    assert!(again.is_empty());
    let kept: Vec<Invoice> = office.get("/invoices/2026-11").await.json();
    assert_eq!(kept.len(), 1);
    let entries: Slice<Entry> = office.get("/entries").await.json();
    let billed = entries.items.iter().map(|entry| entry.billed);
    assert_eq!(billed.collect::<Vec<_>>(), [true, true, false, false]);
}

#[scafra::test]
async fn mistakes_are_refused(app: TestApp) {
    let office = app.as_user("office");
    assert_eq!(work(&office, 7, "2026-11-01", 60).await, 404);
    let acme = add_customer(&office, "Acme").await.id;
    assert_eq!(work(&office, acme, "2026-11-01", 0).await, 400);
    office.post("/invoices/november").await.assert_status(400);
    app.get("/customers").await.assert_status(401);
}
