use std::{sync::atomic::Ordering, time::Duration};

use scafra::{prelude::*, test::TestApp};
use scafra_mail::Outbox;

use crate::{
    calls::Payments,
    components::{Addresses, OrderReport, Orders, Primary},
    data::{Counter, Order},
    documents::{Document, Documents},
    events::{Checkout, Tally},
    hooks::Cache,
    messages::{Reserved, Sender},
    metrics::{NewSale, Till},
    prices::{Price, PriceList},
    reports::{Sale, Sales},
    routes::PlaceOrder,
    work::Reports,
};

// [test]
struct FakeOrders;

impl Orders for FakeOrders {
    fn count(&self) -> usize {
        41
    }
}

fn fake_orders() -> Arc<dyn Orders> {
    Arc::new(FakeOrders)
}

#[scafra::test(replace(fake_orders))]
async fn a_report_has_the_number_of_orders(report: Arc<OrderReport>) {
    assert_eq!(report.text(), "ada: 41 orders, 3 places free");
}

#[scafra::test]
async fn only_known_people_order(app: TestApp) {
    let order = PlaceOrder {
        customer: "ada@example.com".into(),
        total_cents: 500,
    };
    app.post("/orders").json(&order).await.assert_status(401);
    app.as_user("ada")
        .post("/orders")
        .json(&order)
        .await
        .assert_status(201);
}
// [/test]

// [clock]
#[scafra::test]
async fn abandoned_orders_are_deleted(app: TestApp) {
    app.advance(Duration::from_secs(24 * 3600)).await; // and waits for the jobs
    app.run_job("clean_up").await; // now, whatever the time is
}
// [/clock]

#[scafra::test]
async fn the_database_does_what_the_guide_says(counter: Arc<Counter>, sales: Arc<dyn Sales>) {
    let order = |customer: &str| Order {
        id: 0,
        customer: customer.to_owned(),
    };
    counter.place(order("ada")).await.unwrap();
    let second = counter.place_by_hand(order("ada")).await.unwrap();
    assert_eq!(second.id, 2);
    let sale = |total| Sale { id: 0, total };
    sales.insert(sale(5)).await.unwrap();
    sales.insert(sale(50)).await.unwrap();
    assert_eq!(sales.large(10).await.unwrap().len(), 1);
}

#[scafra::test]
async fn work_is_done_afterwards(
    app: TestApp,
    checkout: Arc<Checkout>,
    reports: Arc<Reports>,
    sender: Arc<Sender>,
    tally: Arc<Tally>,
    reserved: Arc<Reserved>,
) {
    checkout.finish(4).await.unwrap();
    assert_eq!(tally.orders.load(Ordering::Relaxed), 4);
    reports.order(9).await.unwrap();
    sender.placed(1, 70).await.unwrap();
    app.settle().await;
    assert_eq!(tally.orders.load(Ordering::Relaxed), 9);
    assert_eq!(reserved.total.load(Ordering::Relaxed), 70);

    let clerk = app.as_user("ada").with_roles(["clerk"]);
    let flow = clerk.post("/reports").json(&[10, 12, 11]).await;
    flow.assert_status(200);
    app.settle().await;
    assert_eq!(tally.orders.load(Ordering::Relaxed), 1012);
}

#[scafra::test]
async fn components_are_there(
    cache: Arc<Cache>,
    addresses: Arc<Addresses>,
    #[qualifier(Primary)] primary: Arc<String>,
    prices: Arc<PriceList>,
    till: Arc<Till>,
    payments: Arc<dyn Payments>,
    client: reqwest::Client,
    documents: Arc<Documents>,
) {
    assert!(cache.warm.load(Ordering::Relaxed));
    assert_eq!(addresses.first(), "primary");
    assert_eq!(*primary, "primary");
    // The supplier is closed at first, so this is the second try, and then the cache.
    let price = prices.price(7).await.unwrap();
    assert_eq!(price, Price { item: 7, cents: 1 });
    assert_eq!(prices.price(7).await.unwrap(), price);
    prices.change(price).await.unwrap();
    assert_eq!(prices.price(7).await.unwrap().cents, 3);
    assert_eq!(till.sell(NewSale { total: 5 }, true).await.unwrap(), 5);
    assert!(client.get("http://127.0.0.1:1").build().is_ok());
    assert!(payments.find(1).await.is_err(), "nothing leaves a test");
    let document = Document {
        owner: "ada".into(),
        text: String::new(),
    };
    let write = || documents.write(document.clone(), "new".into());
    assert!(CurrentUser::new("bob").run(write()).await.is_err());
    let written = CurrentUser::new("ada").run(write()).await.unwrap();
    assert_eq!(written.text, "new");
}

#[scafra::test]
async fn the_routes_answer(app: TestApp) {
    let ada = app.as_user("ada");
    assert_eq!(ada.get("/basket").await.text(), "2 things in your basket");
    assert_eq!(ada.get("/api/v1/products/3").await.text(), "3");
    ada.get("/api/v2/products/3").await.assert_status(200);
    ada.get("/orders/1").await.assert_status(404);

    let tea = ada.get("/teas/1").await.assert_status(200);
    let tag = tea.header("etag").unwrap();
    let change = |tag: &str| {
        let change = ada.put("/teas/1").header("if-match", tag);
        change
            .header("content-type", "application/json")
            .body(tea.text())
    };
    change(tag).await.assert_status(200);
    change(tag).await.assert_status(412);

    let form = |email: &str| ada.post("/desk").form(&[("email", email)]);
    let page = form("ada").await.assert_status(422).text();
    assert!(page.contains("value=\"ada\""), "{page}");
    form("ada@example.com").await.assert_status(303);
    let outbox = app.shared::<Outbox>();
    assert_eq!(outbox.all().len(), 1);
}

#[scafra::test(replace(fake_orders))]
async fn a_test_receives_the_replacement(orders: Arc<dyn Orders>) {
    assert_eq!(orders.count(), 41);
}
