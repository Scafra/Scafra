//! Turns hours into invoices.

mod month;

use customers::{Customer, Customers};
use scafra::prelude::*;
use serde::{Deserialize, Serialize};
use timesheets::Timesheets;

pub use month::Month;

#[derive(Debug, Clone, Serialize, Deserialize, Config)]
#[config(prefix = "invoicing")]
#[serde(default)]
pub struct InvoicingSettings {
    /// The hours of a month are rounded up to this many minutes.
    pub round_up_to_minutes: u32,
}

impl Default for InvoicingSettings {
    fn default() -> Self {
        Self {
            round_up_to_minutes: 15,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Entity)]
#[entity(table = "invoices", migrations = "../database/migrations")]
pub struct Invoice {
    #[id]
    pub id: i64,
    pub customer_id: i64,
    pub month: String,
    pub minutes: i64,
    pub amount_cents: i64,
}

#[repository(migrations = "../database/migrations")]
pub trait Invoices: Crud<Invoice, i64> {
    #[query("select * from invoices where month = :month order by id")]
    async fn of_month(&self, month: &str) -> Result<Vec<Invoice>, DataError>;
}

#[service]
pub struct Billing {
    customers: Arc<dyn Customers>,
    timesheets: Arc<Timesheets>,
    invoices: Arc<dyn Invoices>,
    settings: Settings<InvoicingSettings>,
}

impl Billing {
    pub async fn of_month(&self, month: Month) -> Result<Vec<Invoice>, DataError> {
        self.invoices.of_month(&month.to_string()).await
    }

    /// Writes one invoice for each customer with work that is not billed. A
    /// second run finds nothing, unless hours were added in the meantime.
    pub async fn invoice(&self, month: Month) -> Result<Vec<Invoice>, DataError> {
        let mut written = Vec::new();
        for customer in self.customers.all().await? {
            written.extend(self.invoice_customer(&customer, month).await?);
        }
        Ok(written)
    }

    /// The invoice and the marks on the hours are in tables of two modules, and
    /// are saved together.
    #[transactional]
    async fn invoice_customer(
        &self,
        customer: &Customer,
        month: Month,
    ) -> Result<Option<Invoice>, DataError> {
        let (from, until) = (month.first_day(), month.next().first_day());
        let work = self.timesheets.unbilled(customer.id, from, until).await?;
        if work.is_empty() {
            return Ok(None);
        }
        let step = i64::from(self.settings.round_up_to_minutes.max(1));
        let worked = work.iter().map(|entry| entry.minutes).sum::<i64>();
        let minutes = (worked + step - 1) / step * step;
        let invoice = Invoice {
            id: 0,
            customer_id: customer.id,
            month: month.to_string(),
            minutes,
            amount_cents: minutes * customer.hourly_rate_cents / 60,
        };
        let invoice = self.invoices.insert(invoice).await?;
        self.timesheets.mark_billed(&work).await?;
        Ok(Some(invoice))
    }
}

scafra::module!();
