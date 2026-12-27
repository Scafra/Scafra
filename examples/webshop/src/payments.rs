//! How the money arrives.
//!
//! [`Payments`] is what the shop needs from a provider such as Stripe, Nets or
//! QuickPay. `TestPayments` is one without money, for development and tests.
//! To use a real one:
//!
//! 1. Write a service that implements [`Payments`], with
//!    `#[service(when = "payments.provider = stripe")]`.
//! 2. Add a route for the message that the provider sends when somebody has
//!    paid. Check the signature of the message and the amount, and call
//!    `Checkout::paid`. It can be called more than once.
//!
//! The browser of the customer never decides whether an order is paid.

use askama::Template;
use scafra::{data::async_trait, prelude::*, web::axum::response::Redirect};
use scafra_session::Session;
use scafra_views::View;

use crate::{
    checkout::{Checkout, Paid},
    orders::{Order, Orders},
    pages::{Frame, Message},
};

#[async_trait]
pub trait Payments: Send + Sync {
    /// Begins a payment and returns the address where the customer pays.
    async fn begin(&self, order: &Order) -> Result<String>;
}

/// Pays with a click. Only where `payments.provider` is `test`, and there is no
/// such setting in production.
#[service(when = "payments.provider = test")]
pub struct TestPayments {}

#[async_trait]
impl Payments for TestPayments {
    async fn begin(&self, order: &Order) -> Result<String> {
        Ok(format!("/payments/test/{}", order.secret))
    }
}

#[derive(Template)]
#[template(path = "test_payment.html")]
struct TestPaymentPage {
    frame: Frame,
    order: Order,
}

#[get("/payments/test/{order}")]
#[public]
async fn test_payment(
    test: Option<Arc<TestPayments>>,
    frame: Frame,
    orders: Arc<dyn Orders>,
    Path(order): Path<String>,
) -> Result<Response> {
    let order = orders.by_secret(&order).await?;
    let order = order.filter(|_| test.is_some()).ok_or(AppError::NotFound)?;
    if !order.is_pending() {
        return Ok(Redirect::to(&order.path()).into_response());
    }
    Ok(View(TestPaymentPage { frame, order }).into_response())
}

#[post("/payments/test/{order}/{answer}")]
#[public]
async fn test_answer(
    test: Option<Arc<TestPayments>>,
    checkout: Arc<Checkout>,
    session: Session,
    Path((order, answer)): Path<(String, String)>,
) -> Result<Redirect> {
    if test.is_none() {
        return Err(AppError::NotFound);
    }
    let text = match answer.as_str() {
        "pay" => match checkout.paid(&order).await? {
            Paid::Now | Paid::Before => "Thank you. We have sent you a mail.",
            Paid::TooLate => "The order had expired. You get your money back.",
        },
        "refuse" => "The payment was refused. You can try again.",
        _ => return Err(AppError::NotFound),
    };
    Message::tell(&session, text)?;
    Ok(Redirect::to(&format!("/orders/{order}")))
}
