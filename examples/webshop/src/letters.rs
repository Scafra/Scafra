//! Mail to customers. It is written after the commit and in the background, so
//! a slow mail server does not hold up a payment.
//!
//! While you develop, mail is not sent. It is at <http://127.0.0.1:8080/_scafra>.

use askama::Template;
use scafra::prelude::*;
use scafra_mail::{Mail, Mailer};

use crate::{
    orders::{Order, OrderLine, OrderLines, OrderPaid, OrderShipped},
    settings::ShopSettings,
};

#[derive(Template)]
#[template(path = "mail.html")]
struct Letter<'a> {
    text: &'a str,
    order: &'a Order,
    lines: Vec<OrderLine>,
    link: String,
}

#[service]
pub struct Letters {
    mailer: Mailer,
    lines: Arc<dyn OrderLines>,
    settings: Settings<ShopSettings>,
}

impl Letters {
    async fn send(&self, order: &Order, subject: &str, text: &str) -> Result<()> {
        let letter = Letter {
            text,
            order,
            lines: self.lines.of(order.id).await?,
            link: self.settings.address(&order.path()),
        };
        let mail = Mail::to(&order.email)
            .subject(format!("{subject} (order {})", order.number()))
            .html(letter.render().map_err(AppError::internal)?);
        self.mailer.send(mail).await?;
        Ok(())
    }
}

#[on_event(background)]
async fn thank(event: &OrderPaid, letters: Arc<Letters>) -> Result<()> {
    let text = "Thank you for your order. We write again when it is on its way.";
    letters.send(&event.order, "Thank you", text).await
}

#[on_event(background)]
async fn on_its_way(event: &OrderShipped, letters: Arc<Letters>) -> Result<()> {
    let text = "Your order is on its way. It arrives within a few days.";
    letters.send(&event.order, "On its way", text).await
}
