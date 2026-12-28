use std::{sync::atomic::Ordering, time::Duration};

use scafra::{jobs::JobQueue, prelude::*, test::TestApp};
use scafra_mail::Outbox;

use crate::{
    calls::Payments,
    components::{Addresses, OrderReport, Orders, Primary},
    data::{open_ticket, Counter, Order, Orders as OrderRows, Tickets},
    documents::{Document, Documents},
    events::{Checkout, Tally},
    hooks::Cache,
    messages::{Reserved, Sender},
    metrics::{NewSale, Till},
    prices::{Price, PriceAsked, PriceList, Quoted},
    reports::{Sale, Sales},
    routes::PlaceOrder,
    work::{CloseOrder, Reports},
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
async fn rows_pages_and_assigned_ids(
    app: TestApp,
    counter: Arc<Counter>,
    orders: Arc<dyn OrderRows>,
    tickets: Arc<dyn Tickets>,
) {
    let order = |customer: &str| Order {
        id: 0,
        customer: customer.to_owned(),
    };
    for customer in ["bob", "ada", "ada"] {
        counter.place(order(customer)).await.unwrap();
    }
    let totals = orders.totals().await.unwrap();
    let totals: Vec<_> = totals
        .iter()
        .map(|total| (total.customer.as_str(), total.orders))
        .collect();
    assert_eq!(totals, [("ada", 2), ("bob", 1)]);

    let ada = app.as_user("ada");
    let second = ada.get("/orders?page=1&size=2").await.assert_status(200);
    let second = second.json::<Slice<Order>>();
    assert_eq!((second.items.len(), second.has_next), (1, false));

    let ticket = open_ticket(tickets.as_ref(), "the printer").await.unwrap();
    assert_eq!(tickets.get(&ticket.id).await.unwrap().title, "the printer");
}

#[scafra::test]
async fn a_problem_with_thiserror_can_fail_a_job(app: TestApp, queue: JobQueue) {
    let id = queue.add(&CloseOrder { order: 1 }).await.unwrap();
    app.settle().await;
    let job = queue.find(&id).await.unwrap().unwrap();
    assert_eq!(
        job.last_error.as_deref(),
        Some("the order is closed already")
    );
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

    let form = |email: &str| {
        ada.post("/desk")
            .form(&[("email", email), ("note", "by 5")])
    };
    let page = form("ada").await.assert_status(422).text();
    assert!(page.contains("value=\"ada\""), "{page}");
    assert!(page.contains(r#"name="note">by 5</textarea>"#), "{page}");
    form("ada@example.com").await.assert_status(303);
    let outbox = app.shared::<Outbox>();
    assert_eq!(outbox.all().len(), 1);
}

#[scafra::test(replace(fake_orders))]
async fn a_test_receives_the_replacement(orders: Arc<dyn Orders>) {
    assert_eq!(orders.count(), 41);
}

#[scafra::test]
async fn a_message_waits_for_an_open_circuit_of_its_function(
    app: TestApp,
    messages: scafra_messaging::Messages,
    quoted: Arc<Quoted>,
) {
    // The supplier is closed the first time, which opens the circuit.
    messages.send(&PriceAsked { item: 7 }).await.unwrap();
    let report = || {
        let all = messages.consumers();
        let quote = all
            .iter()
            .find(|consumer| consumer.name == "quote")
            .cloned();
        quote.map(|quote| (quote.handled, quote.dead, quote.failures))
    };
    let started = std::time::Instant::now();
    while report() != Some((0, 0, 1)) || started.elapsed() < Duration::from_millis(300) {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "{:?}",
            report()
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(app
        .shared::<scafra_messaging::KeptMessages>()
        .dead()
        .is_empty());

    app.advance(Duration::from_secs(31)).await;
    app.settle().await;
    assert_eq!(quoted.prices.load(Ordering::Relaxed), 1);
    assert_eq!(report(), Some((1, 0, 1)));
}
