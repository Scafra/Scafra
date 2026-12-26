use std::time::Duration;

use scafra::prelude::*;
use scafra_client::{FakeHttp, Reply};
use serde_json::{json, Value};

use crate::orders::{NewLine, NewOrder, Order, Status};

const RESERVE: &str = "PUT /reservations/*";
const RELEASE: &str = "DELETE /reservations/*";

/// Says what the catalog answers. The last answer stays.
fn catalog(app: &TestApp, call: &str, replies: impl IntoIterator<Item = Reply>) {
    let http = app.shared::<FakeHttp>();
    for reply in replies {
        http.answer("catalog", call, reply);
    }
}

fn reserved() -> Reply {
    Reply::json(&json!({"total_cents": 200, "a_new_field": true}))
}

async fn place(app: &TestApp) -> Order {
    let lines = vec![NewLine {
        product_id: 1,
        quantity: 2,
    }];
    let customer = "ada@example.com".to_owned();
    let new = NewOrder { customer, lines };
    let answer = app.post("/orders").json(&new).await;
    answer.assert_status(201).json()
}

async fn find(app: &TestApp, order: &Order) -> Order {
    app.get(&format!("/orders/{}", order.id)).await.json()
}

#[scafra::test]
async fn the_catalog_decides_about_an_order(app: TestApp) {
    let sold_out = Reply::status(409).with_json(&json!({"code": "sold_out"}));
    catalog(&app, RESERVE, [reserved(), sold_out]);
    let shop = app.with_contract().as_user("shop");
    let order = place(&shop).await;
    assert_eq!(
        (order.status, order.total_cents),
        (Status::Confirmed, Some(200))
    );
    let sent = &app.shared::<FakeHttp>().sent("catalog")[0];
    assert_eq!(sent.path, format!("/reservations/{}", order.id));
    assert_eq!(
        sent.header("authorization"),
        Some("Bearer token-of-the-catalog")
    );
    assert_eq!(
        sent.json::<Value>(),
        json!({"lines": [{"product_id": 1, "quantity": 2}]})
    );

    let order = place(&shop).await;
    assert_eq!((order.status, order.total_cents), (Status::Rejected, None));
    app.get("/orders").await.assert_status(401);
}

#[scafra::test]
async fn an_order_waits_when_the_catalog_does_not_answer(app: TestApp) {
    let shop = app.as_user("shop");
    let answers = [
        Reply::unreachable(),
        Reply::timeout(),
        Reply::status(401),
        reserved(),
    ];
    catalog(&app, RESERVE, answers);
    let order = place(&shop).await;
    assert_eq!(order.status, Status::Pending);
    for expected in [Status::Pending, Status::Pending, Status::Confirmed] {
        app.advance(Duration::from_secs(10)).await;
        assert_eq!(find(&shop, &order).await.status, expected);
    }
    // Every question was about the same reservation.
    let sent = app.shared::<FakeHttp>().sent("catalog");
    assert_eq!(sent.len(), 4);
    assert!(sent.iter().all(|call| call.path == sent[0].path));
}

#[scafra::test]
async fn a_cancelled_order_is_finished_by_the_job(app: TestApp) {
    let shop = app.as_user("shop");
    catalog(&app, RESERVE, [reserved(), Reply::status(409)]);
    catalog(&app, RELEASE, [Reply::status(503), Reply::status(204)]);
    let cancel = |order: &Order| shop.post(&format!("/orders/{}/cancel", order.id));
    let order = place(&shop).await;
    let answer: Order = cancel(&order).await.assert_status(200).json();
    assert_eq!(answer.status, Status::Cancelling);
    app.run_job("finish_orders").await;
    assert_eq!(find(&shop, &order).await.status, Status::Cancelled);
    // Twice is the same as once, and a rejected order has nothing to cancel.
    cancel(&order).await.assert_status(200);
    let rejected = place(&shop).await;
    let answer = cancel(&rejected).await.assert_status(409);
    assert!(answer.text().contains("not_confirmed"));
}
