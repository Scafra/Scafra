//! From a basket to an order.

use std::time::Duration;

use askama::Template;
use scafra::{
    data::chrono::{DateTime, Utc},
    prelude::*,
    security::tokens,
    web::axum::response::Redirect,
};
use scafra_session::Session;
use scafra_views::{Submitted, View};
use serde::Deserialize;

use crate::{
    basket::{Basket, Bill, Till},
    catalog::Products,
    orders::{Order, OrderLine, OrderLines, OrderPaid, Orders, Status},
    pages::Frame,
    payments::Payments,
    settings::ShopSettings,
};

#[derive(Deserialize, Validate)]
pub struct Customer {
    #[validate(length(min = 1, max = 100))]
    name: String,
    #[validate(email, length(max = 200))]
    email: String,
    #[validate(length(min = 1, max = 200))]
    address: String,
    #[validate(length(min = 3, max = 10))]
    postcode: String,
    #[validate(length(min = 1, max = 100))]
    city: String,
    /// The total that the person saw.
    total_cents: i64,
}

pub enum Placed {
    Order(Order),
    /// Somebody else was faster, or the staff changed a price.
    BasketChanged(&'static str),
}

#[derive(Debug, PartialEq)]
pub enum Paid {
    Now,
    Before,
    TooLate,
}

/// Why nothing was saved. It is not an error for the person, but it has to undo
/// the transaction.
enum Refused {
    Changed(&'static str),
    Failed(AppError),
}

impl<E: Into<AppError>> From<E> for Refused {
    fn from(error: E) -> Self {
        Self::Failed(error.into())
    }
}

#[service]
pub struct Checkout {
    till: Arc<Till>,
    products: Arc<dyn Products>,
    orders: Arc<dyn Orders>,
    lines: Arc<dyn OrderLines>,
    settings: Settings<ShopSettings>,
    events: Events,
    clock: Clock,
}

impl Checkout {
    pub async fn place(&self, customer: Customer, basket: &Basket) -> Result<Placed> {
        match self.save(customer, basket).await {
            Ok(order) => Ok(Placed::Order(order)),
            Err(Refused::Changed(why)) => Ok(Placed::BasketChanged(why)),
            Err(Refused::Failed(error)) => Err(error),
        }
    }

    /// Takes the products from the stock and writes the order, or does nothing.
    #[transactional]
    async fn save(&self, customer: Customer, basket: &Basket) -> Result<Order, Refused> {
        let bill = self.till.bill(basket).await?;
        if bill.lines.is_empty() || bill.total_cents != customer.total_cents {
            return Err(Refused::Changed(
                "Something in your basket has changed. Look at it before you buy.",
            ));
        }
        let order = Order {
            id: 0,
            secret: tokens::generate()?,
            status: Status::Pending,
            name: customer.name.trim().to_owned(),
            email: customer.email.trim().to_owned(),
            address: customer.address.trim().to_owned(),
            postcode: customer.postcode.trim().to_owned(),
            city: customer.city.trim().to_owned(),
            delivery_cents: bill.delivery_cents,
            total_cents: bill.total_cents,
            created_at: DateTime::default(),
        };
        let order = self.orders.insert(order).await?;
        for line in bill.lines {
            let product = line.product;
            if self.products.take(product.id, line.quantity).await? == 0 {
                return Err(Refused::Changed(
                    "There are not enough left of something in your basket.",
                ));
            }
            let line = OrderLine {
                id: 0,
                order_id: order.id,
                product_id: product.id,
                name: product.name,
                price_cents: product.price_cents,
                quantity: line.quantity,
            };
            self.lines.insert(line).await?;
        }
        Ok(order)
    }

    /// The money has arrived. It can be told more than once.
    #[transactional]
    pub async fn paid(&self, secret: &str) -> Result<Paid> {
        let order = self.orders.by_secret(secret).await?;
        let mut order = order.ok_or(AppError::NotFound)?;
        if self
            .orders
            .change(order.id, Status::Pending, Status::Paid)
            .await?
            == 1
        {
            order.status = Status::Paid;
            self.events.publish(OrderPaid { order }).await?;
            return Ok(Paid::Now);
        }
        if order.status == Status::Expired {
            warn!(
                order = order.number(),
                "paid too late, so the money must be sent back"
            );
            return Ok(Paid::TooLate);
        }
        Ok(Paid::Before)
    }

    /// Puts the products of an unpaid order back on the shelf.
    #[transactional]
    async fn expire(&self, order: &Order) -> Result<(), DataError> {
        if self
            .orders
            .change(order.id, Status::Pending, Status::Expired)
            .await?
            == 0
        {
            return Ok(());
        }
        for line in self.lines.of(order.id).await? {
            self.products
                .put_back(line.product_id, line.quantity)
                .await?;
        }
        Ok(())
    }
}

#[scheduled(every = "1m", lock)]
async fn expire_unpaid_orders(
    checkout: Arc<Checkout>,
    orders: Arc<dyn Orders>,
) -> Result<(), DataError> {
    let wait = Duration::from_secs(u64::from(checkout.settings.minutes_to_pay) * 60);
    let before = DateTime::<Utc>::from(checkout.clock.now() - wait);
    for order in orders.unpaid(before).await? {
        checkout.expire(&order).await?;
    }
    Ok(())
}

#[derive(Template)]
#[template(path = "checkout.html")]
struct CheckoutPage {
    frame: Frame,
    bill: Bill,
    form: Submitted<Customer>,
}

#[get("/checkout")]
#[public]
async fn checkout_page(frame: Frame, session: Session, till: Arc<Till>) -> Result<Response> {
    let bill = till.bill(&Basket::of(&session)).await?;
    if !bill.can_be_bought() {
        return Ok(Redirect::to("/basket").into_response());
    }
    let form = Submitted::empty();
    Ok(View(CheckoutPage { frame, bill, form }).into_response())
}

#[post("/checkout")]
#[public]
#[limits(rate = "20/1m")]
async fn buy(
    frame: Frame,
    session: Session,
    till: Arc<Till>,
    checkout: Arc<Checkout>,
    payments: Arc<dyn Payments>,
    form: Submitted<Customer>,
) -> Result<Response> {
    let basket = Basket::of(&session);
    let customer = match form.accept() {
        Ok(customer) => customer,
        Err(form) => {
            let bill = till.bill(&basket).await?;
            return Ok(View(CheckoutPage { frame, bill, form }).invalid());
        }
    };
    let order = match checkout.place(customer, &basket).await? {
        Placed::Order(order) => order,
        Placed::BasketChanged(why) => {
            crate::pages::Message::tell(&session, why)?;
            return Ok(Redirect::to("/basket").into_response());
        }
    };
    Basket::empty(&session);
    Ok(Redirect::to(&payments.begin(&order).await?).into_response())
}

#[derive(Template)]
#[template(path = "order.html")]
struct OrderPage {
    frame: Frame,
    order: Order,
    lines: Vec<OrderLine>,
}

/// Whoever has the address may see it. It is in the mail.
#[get("/orders/{order}")]
#[public]
async fn order(
    frame: Frame,
    orders: Arc<dyn Orders>,
    lines: Arc<dyn OrderLines>,
    Path(order): Path<String>,
) -> Result<View<OrderPage>> {
    let order = orders.by_secret(&order).await?.ok_or(AppError::NotFound)?;
    let lines = lines.of(order.id).await?;
    Ok(View(OrderPage {
        frame,
        order,
        lines,
    }))
}

/// Another try after a payment that was refused.
#[post("/orders/{order}/pay")]
#[public]
async fn pay(
    orders: Arc<dyn Orders>,
    payments: Arc<dyn Payments>,
    Path(order): Path<String>,
) -> Result<Redirect> {
    let order = orders.by_secret(&order).await?.ok_or(AppError::NotFound)?;
    if !order.is_pending() {
        return Ok(Redirect::to(&order.path()));
    }
    Ok(Redirect::to(&payments.begin(&order).await?))
}
