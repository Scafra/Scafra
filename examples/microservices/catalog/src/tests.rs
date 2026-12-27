use scafra::test::TestApp;

use crate::{
    products::Product,
    reservations::{Line, Reserved, Wanted},
};

const BEANS: i64 = 1;
const KETTLE: i64 = 4;

fn wanted(lines: &[(i64, i64)]) -> Wanted {
    let line = |&(product_id, quantity)| Line {
        product_id,
        quantity,
    };
    Wanted {
        lines: lines.iter().map(line).collect(),
    }
}

async fn stock(app: &TestApp, id: i64) -> i64 {
    let product: Product = app.get(&format!("/products/{id}")).await.json();
    product.stock
}

#[scafra::test]
async fn the_same_request_twice_reserves_once(app: TestApp) {
    let orders = app.with_contract().as_user("orders");
    for _ in 0..2 {
        let reserved: Reserved = orders
            .put("/reservations/a")
            .json(&wanted(&[(BEANS, 2), (KETTLE, 1)]))
            .await
            .assert_status(200)
            .json();
        assert_eq!(reserved.total_cents, 2 * 14900 + 89900);
    }
    assert_eq!(
        (stock(&app, BEANS).await, stock(&app, KETTLE).await),
        (38, 0)
    );
    let other = orders
        .put("/reservations/a")
        .json(&wanted(&[(BEANS, 3)]))
        .await
        .assert_status(409);
    assert!(other.text().contains("id_used"));
}

#[scafra::test]
async fn nothing_is_taken_when_one_product_is_sold_out(app: TestApp) {
    let orders = app.as_user("orders");
    let answer = orders
        .put("/reservations/a")
        .json(&wanted(&[(BEANS, 2), (KETTLE, 2)]))
        .await
        .assert_status(409);
    assert!(answer.text().contains("sold_out"));
    assert_eq!(
        (stock(&app, BEANS).await, stock(&app, KETTLE).await),
        (40, 1)
    );
}

#[scafra::test]
async fn a_release_puts_back_once_and_for_good(app: TestApp) {
    let orders = app.as_user("orders");
    let order = wanted(&[(KETTLE, 1)]);
    orders
        .put("/reservations/a")
        .json(&order)
        .await
        .assert_status(200);
    for _ in 0..2 {
        orders.delete("/reservations/a").await.assert_status(204);
        assert_eq!(stock(&app, KETTLE).await, 1);
    }
    // A slow copy of the first request does not take the kettle again.
    let late = orders
        .put("/reservations/a")
        .json(&order)
        .await
        .assert_status(409);
    assert!(late.text().contains("released"));
    assert_eq!(stock(&app, KETTLE).await, 1);
}

#[scafra::test]
async fn everybody_reads_but_only_services_reserve(app: TestApp) {
    app.get("/products").await.assert_status(200);
    app.put("/reservations/a")
        .json(&wanted(&[(BEANS, 1)]))
        .await
        .assert_status(401);
    app.put("/reservations/a")
        .header("authorization", "Bearer only-for-tests")
        .json(&wanted(&[(BEANS, 1)]))
        .await
        .assert_status(200);
}
