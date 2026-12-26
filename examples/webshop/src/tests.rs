//! Every way through the shop, as a browser sees it.

use std::time::Duration;

use scafra::{prelude::*, test::TestResponse};
use scafra_mail::Outbox;

const MUG: i64 = 1;
const LANTERN: i64 = 6;
const BLANKET: i64 = 8;

async fn send(browser: &TestApp, path: &str, fields: &[(&str, &str)]) -> TestResponse {
    browser.post(path).form(fields).await
}

async fn add(browser: &TestApp, product: i64, quantity: &str) {
    let path = format!("/basket/{product}/add");
    let answer = send(browser, &path, &[("quantity", quantity)]).await;
    assert_eq!(
        answer.assert_status(303).header("location"),
        Some("/basket")
    );
}

/// Fills in the checkout and returns where the browser is sent.
async fn buy(browser: &TestApp, total: &str) -> String {
    let form = [
        ("name", "Ada Berg"),
        ("email", "ada@example.com"),
        ("address", "Strandvejen 1"),
        ("postcode", "2900"),
        ("city", "Hellerup"),
        ("total_cents", total),
    ];
    let answer = send(browser, "/checkout", &form).await.assert_status(303);
    answer.header("location").unwrap().to_owned()
}

async fn page(browser: &TestApp, path: &str) -> String {
    browser.get(path).await.assert_status(200).text()
}

async fn staff(app: &TestApp) -> TestApp {
    let browser = app.browser();
    let form = [
        ("email", "Staff@example.com "),
        ("password", "a nordhus password"),
        ("next", "/staff/products"),
    ];
    let answer = send(&browser, "/staff/login", &form).await;
    assert_eq!(
        answer.assert_status(303).header("location"),
        Some("/staff/products")
    );
    browser
}

#[scafra::test]
async fn people_find_products(app: TestApp) {
    let front = page(&app, "/").await;
    assert!(front.contains("Havn mug") && front.contains("1,299.00 kr."));
    let light = page(&app, "/categories/light").await;
    assert!(light.contains("Fyr lantern") && !light.contains("Havn mug"));
    let found = page(&app, "/search?q=WOOL").await;
    assert!(found.contains("Uld blanket") && !found.contains("Havn mug"));
    let nothing = page(&app, "/search?q=%25%3Cb%3E").await;
    assert!(nothing.contains("Nothing was found") && !nothing.contains("<b>"));
    let blanket = page(&app, &format!("/products/{BLANKET}")).await;
    assert!(blanket.contains("Sold out") && !blanket.contains("Put in the basket"));
    for missing in ["/products/999", "/categories/cars", "/orders/guess"] {
        app.get(missing).await.assert_status(404);
    }
}

#[scafra::test]
async fn an_order_goes_from_the_basket_to_the_post_office(app: TestApp) {
    let ada = app.browser();
    add(&ada, MUG, "1").await;
    add(&ada, MUG, "1").await;
    let basket = page(&ada, "/basket").await;
    assert!(basket.contains("378.00 kr.") && basket.contains("427.00 kr."));
    let payment = buy(&ada, "42700").await;
    assert!(page(&ada, "/basket").await.contains("nothing in it yet"));

    // The first try is refused.
    let answer = send(&ada, &format!("{payment}/refuse"), &[]).await;
    let order = answer.header("location").unwrap().to_owned();
    let shown = page(&ada, &order).await;
    assert!(shown.contains("The payment was refused") && shown.contains("Not paid"));
    let again = send(&ada, &format!("{order}/pay"), &[]).await;
    assert_eq!(again.header("location"), Some(payment.as_str()));
    // A provider can tell the same thing twice.
    for _ in 0..2 {
        send(&ada, &format!("{payment}/pay"), &[])
            .await
            .assert_status(303);
    }
    app.settle().await;
    let mails = app.shared::<Outbox>().all();
    assert_eq!(mails.len(), 1);
    assert_eq!(mails[0].subject, "Thank you (order 1001)");
    assert!(mails[0].text.contains(&order), "{}", mails[0].text);

    let staff = staff(&app).await;
    assert!(page(&staff, "/staff").await.contains("Ada Berg"));
    for expected in ["is marked as sent", "Only an order that is paid"] {
        send(&staff, "/staff/orders/1/ship", &[])
            .await
            .assert_status(303);
        assert!(page(&staff, "/staff/orders/1").await.contains(expected));
    }
    app.settle().await;
    let mail = app.shared::<Outbox>().last_to("ada@example.com").unwrap();
    assert_eq!(mail.subject, "On its way (order 1001)");
}

#[scafra::test]
async fn the_last_one_is_sold_once(app: TestApp) {
    let (ada, bob) = (app.browser(), app.browser());
    add(&ada, LANTERN, "1").await;
    add(&bob, LANTERN, "1").await;
    // 449 kr. and 49 kr. for the delivery.
    let payment = buy(&ada, "49800").await;
    assert_eq!(buy(&bob, "49800").await, "/basket");
    let basket = page(&bob, "/basket").await;
    assert!(basket.contains("There are not enough left") && basket.contains("Sold out"));
    let checkout = bob.get("/checkout").await.assert_status(303);
    assert_eq!(checkout.header("location"), Some("/basket"));

    // Ada does not pay, so Bob gets it.
    app.advance(Duration::from_secs(29 * 60)).await;
    assert!(page(&bob, "/basket").await.contains("Sold out"));
    app.advance(Duration::from_secs(3 * 60)).await;
    assert!(buy(&bob, "49800").await.starts_with("/payments/test/"));
    send(&ada, &format!("{payment}/pay"), &[]).await;
    let order = payment.replace("/payments/test", "/orders");
    let shown = page(&ada, &order).await;
    assert!(shown.contains("You get your money back") && shown.contains("Expired"));
}

#[scafra::test]
async fn nobody_pays_another_price_than_the_one_on_the_page(app: TestApp) {
    let ada = app.browser();
    add(&ada, MUG, "1").await;
    // A changed form, or a price that changed after the page was made.
    assert_eq!(buy(&ada, "100").await, "/basket");
    assert!(page(&ada, "/basket").await.contains("has changed"));
    let wrong = [
        ("name", "Ada"),
        ("email", "nowhere"),
        ("address", ""),
        ("postcode", "2900"),
        ("city", "Hellerup"),
        ("total_cents", "1"),
    ];
    let shown = send(&ada, "/checkout", &wrong)
        .await
        .assert_status(422)
        .text();
    assert!(shown.contains(r#"value="Ada""#) && shown.contains(r#"id="email-error""#));
    assert!(shown.contains(r#"id="address-error""#));
    send(&ada, &format!("/basket/{MUG}/add"), &[("quantity", "-5")])
        .await
        .assert_status(400);
}

#[scafra::test]
async fn the_staff_changes_products(app: TestApp) {
    let staff = staff(&app).await;
    let edit = |price: &'static str, version: &'static str| {
        [
            ("name", "Havn mug"),
            ("description", "Blue"),
            ("category", "kitchen"),
            ("price", price),
            ("stock", "3"),
            ("version", version),
        ]
    };
    let shown = send(&staff, "/staff/products/1", &edit("much", "1"))
        .await
        .assert_status(422)
        .text();
    assert!(shown.contains("must be a price"));
    // Somebody buys one while the form is open.
    let ada = app.browser();
    add(&ada, MUG, "1").await;
    buy(&ada, "23800").await;
    send(&staff, "/staff/products/1", &edit("200", "1"))
        .await
        .assert_status(303);
    assert!(page(&staff, "/staff/products")
        .await
        .contains("nothing was saved"));
    send(&staff, "/staff/products/1", &edit("200", "2"))
        .await
        .assert_status(303);
    assert!(page(&staff, "/staff/products").await.contains("200.00 kr."));
    // The box was not ticked, so the shop does not show it any more.
    app.get("/products/1").await.assert_status(404);
    send(&staff, "/staff/products/new", &edit("10", "0"))
        .await
        .assert_status(303);
    assert!(page(&staff, "/staff/products").await.contains("10.00 kr."));
}

#[scafra::test]
async fn the_staff_pages_are_closed(app: TestApp) {
    let browser = app.browser();
    for path in ["/staff", "/staff/orders/1", "/staff/products"] {
        let answer = browser.get(path).await.assert_status(303);
        assert!(answer
            .header("location")
            .unwrap()
            .starts_with("/staff/login"));
    }
    app.post("/staff/orders/1/ship").await.assert_status(401);
    app.as_user("ada").get("/staff").await.assert_status(403);
    let wrong = [("email", "staff@example.com"), ("password", "guess")];
    send(&browser, "/staff/login", &wrong)
        .await
        .assert_status(422);
}

#[scafra::test(config("payments.provider" = "none"), replace(no_payments))]
async fn test_payments_do_not_exist_elsewhere(app: TestApp) {
    app.get("/payments/test/x").await.assert_status(404);
    app.post("/payments/test/x/pay").await.assert_status(404);
}

struct NoPayments;

#[scafra::data::async_trait]
impl crate::payments::Payments for NoPayments {
    async fn begin(&self, _: &crate::orders::Order) -> Result<String> {
        Err(AppError::NotFound)
    }
}

fn no_payments() -> Arc<dyn crate::payments::Payments> {
    Arc::new(NoPayments)
}
