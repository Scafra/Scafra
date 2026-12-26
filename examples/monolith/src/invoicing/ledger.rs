use scafra::{
    data::chrono::{DateTime, Days, NaiveDate, Utc},
    prelude::*,
};
use serde::{Deserialize, Serialize};

use super::PaymentOverdue;
use crate::bookings::{SeatCancelled, SeatConfirmed};

#[derive(Debug, Default, Serialize, Deserialize, Config)]
#[config(prefix = "invoicing")]
pub struct InvoicingSettings {
    pub days_to_pay: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, DbEnum, Schema)]
#[serde(rename_all = "lowercase")]
pub enum InvoiceStatus {
    Open,
    Paid,
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize, Entity, Schema)]
#[entity(table = "invoices")]
pub struct Invoice {
    #[id]
    #[search]
    pub id: i64,
    pub booking_id: String,
    pub email: String,
    pub text: String,
    pub amount_cents: i64,
    #[search]
    pub status: InvoiceStatus,
    #[search]
    pub due_on: NaiveDate,
    pub reminded: bool,
}

#[repository]
pub trait Invoices: Crud<Invoice, i64> {
    #[query("update invoices set status = 'paid' where id = :id and status = 'open'")]
    async fn pay(&self, id: i64) -> Result<u64, DataError>;

    /// An invoice that was paid stays, because somebody has to pay it back.
    #[query(
        "update invoices set status = 'cancelled' where booking_id = :booking and status = 'open'"
    )]
    async fn cancel(&self, booking: &str) -> Result<u64, DataError>;

    #[query(
        "select * from invoices where status = 'open' and reminded = false and due_on < :today
         order by id limit 100"
    )]
    async fn overdue(&self, today: NaiveDate) -> Result<Vec<Invoice>, DataError>;

    #[query("update invoices set reminded = true where id = :id and reminded = false")]
    async fn mark_reminded(&self, id: i64) -> Result<u64, DataError>;
}

#[service]
pub struct Ledger {
    invoices: Arc<dyn Invoices>,
    settings: Settings<InvoicingSettings>,
    events: Events,
    clock: Clock,
}

impl Ledger {
    fn today(&self) -> NaiveDate {
        DateTime::<Utc>::from(self.clock.now()).date_naive()
    }

    async fn write(&self, event: &SeatConfirmed) -> Result<(), DataError> {
        let days = Days::new(self.settings.days_to_pay.into());
        let invoice = Invoice {
            id: 0,
            booking_id: event.booking.id.clone(),
            email: event.booking.email.clone(),
            text: event.course.title.clone(),
            amount_cents: event.course.price_cents,
            status: InvoiceStatus::Open,
            due_on: self.today() + days,
            reminded: false,
        };
        self.invoices.insert(invoice).await?;
        Ok(())
    }

    /// The mark and the event belong together, so nobody is reminded twice.
    #[transactional]
    async fn remind(&self, invoice: Invoice) -> Result<(), DataError> {
        if self.invoices.mark_reminded(invoice.id).await? == 1 {
            self.events.publish(PaymentOverdue { invoice }).await?;
        }
        Ok(())
    }
}

/// Part of the transaction of the booking: no seat without an invoice.
#[on_event]
async fn invoice_the_seat(event: &SeatConfirmed, ledger: Arc<Ledger>) -> Result<(), DataError> {
    ledger.write(event).await
}

#[on_event]
async fn cancel_the_invoice(
    event: &SeatCancelled,
    invoices: Arc<dyn Invoices>,
) -> Result<(), DataError> {
    if invoices.cancel(&event.booking.id).await? == 0 {
        warn!(
            booking = event.booking.id,
            "the invoice was paid, so the money must be sent back"
        );
    }
    Ok(())
}

/// One reminder for each invoice, in the morning.
#[scheduled(cron = "0 8 * * *", lock)]
async fn remind_late_payers(
    ledger: Arc<Ledger>,
    invoices: Arc<dyn Invoices>,
) -> Result<(), DataError> {
    for invoice in invoices.overdue(ledger.today()).await? {
        ledger.remind(invoice).await?;
    }
    Ok(())
}
