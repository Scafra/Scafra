//! Calls that are repeated, and content that did not change.

use std::sync::atomic::{AtomicU32, Ordering};

use scafra::prelude::*;
use scafra::web::{ETag, IfMatch, Problem};
use serde::{Deserialize, Serialize};

#[service]
pub struct Payments {
    #[state]
    made: AtomicU32,
    #[state]
    price: AtomicU32,
}

#[derive(Deserialize, Serialize)]
pub struct Payment {
    amount: u32,
}

#[post("/payments")]
#[public]
#[idempotent(keep = "1h")]
async fn pay(payments: Arc<Payments>, Json(payment): Json<Payment>) -> Result<Created<String>> {
    if payment.amount == 13 {
        payments.made.fetch_add(1, Ordering::SeqCst);
        return Err(AppError::internal(std::io::Error::other(
            "the bank is closed",
        )));
    }
    if payment.amount == 50 {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    }
    let number = payments.made.fetch_add(1, Ordering::SeqCst) + 1;
    Ok(Created::new(format!("{number}: {}", payment.amount)).at(format!("/payments/{number}")))
}

#[post("/refunds")]
#[public]
#[idempotent(required)]
async fn refund() -> &'static str {
    "ok"
}

#[get("/made")]
#[public]
async fn made(payments: Arc<Payments>) -> String {
    payments.made.load(Ordering::SeqCst).to_string()
}

#[get("/price")]
#[public]
#[etag]
async fn price(payments: Arc<Payments>) -> (ETag, String) {
    let price = payments.price.load(Ordering::SeqCst);
    (ETag::version(price), format!("the price is {price}"))
}

#[get("/rules")]
#[public]
#[etag]
async fn rules() -> &'static str {
    "be kind"
}

#[put("/price")]
#[public]
async fn set_price(
    payments: Arc<Payments>,
    seen: IfMatch,
    Json(payment): Json<Payment>,
) -> Result<NoContent, Problem> {
    seen.check(&ETag::version(payments.price.load(Ordering::SeqCst)))?;
    payments.price.store(payment.amount, Ordering::SeqCst);
    Ok(NoContent)
}

#[cfg(test)]
mod tests {
    use scafra::test::TestApp;

    use super::*;

    async fn a_payment_is_made_once(app: TestApp) {
        let pay = |key: &str, amount| {
            app.post("/payments")
                .header("Idempotency-Key", key)
                .json(&Payment { amount })
        };
        let first = pay("a", 5).await.assert_status(201);
        let again = pay("a", 5).await.assert_status(201);
        assert_eq!(first.text(), again.text());
        assert_eq!(again.header("location"), Some("/payments/1"));
        assert_eq!(first.header("idempotency-replayed"), None);
        assert_eq!(again.header("idempotency-replayed"), Some("true"));

        pay("a", 6).await.assert_status(422);
        pay("b", 5).await.assert_status(201);
        // Without a key every call counts.
        let plain = app.post("/payments").json(&Payment { amount: 5 });
        plain.await.assert_status(201);
        assert_eq!(app.get("/made").await.text(), "3");

        // The bank can be asked again after a failure.
        pay("c", 13).await.assert_status(500);
        pay("c", 13).await.assert_status(500);
        assert_eq!(app.get("/made").await.text(), "5");

        let (one, other) = tokio::join!(pay("d", 50), pay("d", 50));
        let mut statuses = [one.status.as_u16(), other.status.as_u16()];
        statuses.sort_unstable();
        assert_eq!(statuses, [201, 409]);
        assert_eq!(app.get("/made").await.text(), "6");

        app.post("/refunds").await.assert_status(400);
        let long = app
            .post("/refunds")
            .header("Idempotency-Key", &"x".repeat(256));
        long.await.assert_status(400);
    }

    #[scafra::test]
    async fn redis_keeps_the_answers(app: TestApp) {
        a_payment_is_made_once(app).await;
    }

    #[scafra::test(config("redis.idempotency" = false))]
    async fn one_instance_keeps_the_answers(app: TestApp) {
        a_payment_is_made_once(app).await;
    }

    #[scafra::test]
    async fn content_that_did_not_change_is_not_sent_again(app: TestApp) {
        for (path, content) in [("/price", "the price is 0"), ("/rules", "be kind")] {
            let first = app.get(path).await.assert_status(200);
            assert_eq!(first.text(), content);
            let tag = first.header("etag").unwrap().to_owned();
            let again = app.get(path).header("If-None-Match", &tag).await;
            assert_eq!(again.status, 304);
            assert_eq!(again.text(), "");
            assert_eq!(again.header("etag"), Some(tag.as_str()));
            let other = app.get(path).header("If-None-Match", "\"other\"").await;
            other.assert_status(200);
        }

        let change = |seen: Option<&str>, amount| {
            let call = app.put("/price").json(&Payment { amount });
            match seen {
                Some(seen) => call.header("If-Match", seen),
                None => call,
            }
        };
        change(None, 7).await.assert_status(428);
        change(Some("\"0\""), 7).await.assert_status(204);
        // Somebody else has seen the old price.
        change(Some("\"0\""), 8).await.assert_status(412);
        change(Some("*"), 9).await.assert_status(204);
        let price = app.get("/price").header("If-None-Match", "\"0\"").await;
        price.assert_status(200);
    }
}
