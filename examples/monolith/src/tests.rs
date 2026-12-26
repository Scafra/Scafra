use std::time::Duration;

use scafra::{
    data::{
        async_trait,
        chrono::{DateTime, Days, NaiveDate, Utc},
    },
    prelude::*,
    test::TestResponse,
};
use scafra_mail::Outbox;
use serde_json::{json, Value};

use crate::{
    bookings::{Booking, NewBooking, Status},
    courses::Course,
    invoicing::{Invoice, Invoices},
};

const DAY: Duration = Duration::from_secs(24 * 3600);

async fn add_course(app: &TestApp, seats: i64) -> Course {
    let in_a_month = DateTime::<Utc>::from(app.clock().now()) + Days::new(30);
    let course = json!({
        "title": "Rust", "starts_on": in_a_month.date_naive(), "price_cents": 850_000, "seats": seats,
    });
    let answer = app.as_user("office").post("/courses").json(&course).await;
    answer.assert_status(201).json()
}

async fn book(app: &TestApp, course: &Course, name: &str) -> TestResponse {
    let new = NewBooking {
        name: name.to_owned(),
        email: format!("{name}@example.com"),
    };
    let path = format!("/courses/{}/bookings", course.id);
    app.post(&path).json(&new).await
}

async fn invoices(app: &TestApp) -> Vec<Value> {
    let answer = app.as_user("office").get("/invoices?sort=id").await;
    answer.assert_status(200).json::<Value>()["items"]
        .as_array()
        .unwrap()
        .clone()
}

async fn taken(app: &TestApp, course: &Course) -> i64 {
    let course: Course = app.get(&format!("/courses/{}", course.id)).await.json();
    course.taken
}

fn last_mail(app: &TestApp, name: &str) -> String {
    let mail = app.shared::<Outbox>().last_to(name).expect("a mail");
    mail.subject
}

#[scafra::test]
async fn a_seat_an_invoice_and_a_mail_come_from_one_booking(app: TestApp) {
    let app = app.with_contract();
    let course = add_course(&app, 2).await;
    let booking: Booking = book(&app, &course, "ada").await.assert_status(201).json();
    assert_eq!(booking.status, Status::Confirmed);
    assert_eq!(taken(&app, &course).await, 1);
    let invoices = invoices(&app).await;
    assert_eq!(invoices.len(), 1);
    assert_eq!(invoices[0]["booking_id"], booking.id);
    assert_eq!(invoices[0]["amount_cents"], 850_000);
    app.settle().await;
    assert_eq!(last_mail(&app, "ada"), "You have a seat");

    let twice = book(&app, &course, "ada").await.assert_status(409);
    assert!(twice.text().contains("booked_already"));
    assert_eq!(taken(&app, &course).await, 1);
}

#[scafra::test]
async fn the_waiting_list_moves_when_somebody_cancels(app: TestApp) {
    let course = add_course(&app, 1).await;
    let ada: Booking = book(&app, &course, "ada").await.json();
    let bob: Booking = book(&app, &course, "bob").await.json();
    assert_eq!(bob.status, Status::Waiting);
    app.settle().await;
    assert_eq!(last_mail(&app, "bob"), "You are on the waiting list");
    assert_eq!(invoices(&app).await.len(), 1);

    for _ in 0..2 {
        let cancelled = app.post(&format!("/bookings/{}/cancel", ada.id)).await;
        cancelled.assert_status(200);
    }
    let bob: Booking = app.get(&format!("/bookings/{}", bob.id)).await.json();
    assert_eq!(bob.status, Status::Confirmed);
    assert_eq!(taken(&app, &course).await, 1);
    let status = |invoice: &Value| invoice["status"].as_str().unwrap().to_owned();
    let all = invoices(&app).await;
    assert_eq!(
        all.iter().map(status).collect::<Vec<_>>(),
        ["cancelled", "open"]
    );
    app.settle().await;
    assert_eq!(last_mail(&app, "bob"), "You have a seat");
}

#[scafra::test]
async fn it_is_too_late_when_the_course_has_started(app: TestApp) {
    let course = add_course(&app, 2).await;
    let ada: Booking = book(&app, &course, "ada").await.json();
    app.advance(DAY * 31).await;
    let late = book(&app, &course, "bob").await.assert_status(409);
    assert!(late.text().contains("course_started"));
    let cancel = format!("/bookings/{}/cancel", ada.id);
    app.post(&cancel).await.assert_status(409);
}

/// Every invoice fails.
struct BrokenInvoices;

fn broken_invoices() -> Arc<dyn Invoices> {
    Arc::new(BrokenInvoices)
}

#[async_trait]
impl Crud<Invoice, i64> for BrokenInvoices {
    async fn insert(&self, _: Invoice) -> Result<Invoice, DataError> {
        Err(DataError::NotFound)
    }
    async fn find(&self, _: &i64) -> Result<Option<Invoice>, DataError> {
        Ok(None)
    }
    async fn update(&self, invoice: &Invoice) -> Result<Invoice, DataError> {
        Ok(invoice.clone())
    }
    async fn delete(&self, _: &i64) -> Result<bool, DataError> {
        Ok(false)
    }
    async fn list(&self, page: Page) -> Result<Slice<Invoice>, DataError> {
        Ok(Slice::from_rows(Vec::new(), page))
    }
    async fn count(&self) -> Result<i64, DataError> {
        Ok(0)
    }
}

#[async_trait]
impl Invoices for BrokenInvoices {
    async fn pay(&self, _: i64) -> Result<u64, DataError> {
        Ok(0)
    }
    async fn cancel(&self, _: &str) -> Result<u64, DataError> {
        Ok(0)
    }
    async fn overdue(&self, _: NaiveDate) -> Result<Vec<Invoice>, DataError> {
        Ok(Vec::new())
    }
    async fn mark_reminded(&self, _: i64) -> Result<u64, DataError> {
        Ok(0)
    }
}

#[scafra::test(replace(broken_invoices))]
async fn no_seat_is_taken_when_the_invoice_fails(app: TestApp) {
    let course = add_course(&app, 1).await;
    book(&app, &course, "ada").await.assert_status(500);
    assert_eq!(taken(&app, &course).await, 0);
    let path = format!("/courses/{}/bookings", course.id);
    let bookings: Vec<Booking> = app.as_user("office").get(&path).await.json();
    assert!(bookings.is_empty());
    app.settle().await;
    assert!(app.shared::<Outbox>().all().is_empty());
}

#[scafra::test]
async fn a_late_payer_is_reminded_once(app: TestApp) {
    let course = add_course(&app, 2).await;
    book(&app, &course, "ada").await.assert_status(201);
    book(&app, &course, "bob").await.assert_status(201);
    let office = app.as_user("office");
    office.post("/invoices/1/paid").await.assert_status(200);
    app.advance(DAY * 14).await;
    assert_eq!(last_mail(&app, "bob"), "You have a seat");
    app.advance(DAY * 3).await;
    app.settle().await;
    assert_eq!(last_mail(&app, "ada"), "You have a seat");
    assert_eq!(last_mail(&app, "bob"), "Have you forgotten your invoice?");
    assert_eq!(app.shared::<Outbox>().all().len(), 3);
}

#[scafra::test]
async fn the_office_is_closed_to_others(app: TestApp) {
    for path in ["/invoices", "/courses/1/bookings"] {
        app.get(path).await.assert_status(401);
    }
    app.post("/courses")
        .json(&json!({}))
        .await
        .assert_status(401);
}

#[scafra::test]
async fn the_modules_know_each_other_in_one_direction(app: TestApp) {
    app.assert_no_module_cycle();
}
