use customers::Customers;
use invoicing::{Billing, Month};
use scafra::{data::chrono::NaiveDate, prelude::*};
use serde::{Deserialize, Serialize};
use timesheets::{Timesheets, Work};

#[derive(Debug, Serialize, Deserialize, Validate, Schema)]
pub struct NewCustomer {
    #[validate(length(min = 1, max = 100))]
    pub name: String,
    #[validate(range(min = 1, max = 10_000_000))]
    pub hourly_rate_cents: i64,
}

#[derive(Debug, Serialize, Deserialize, Schema)]
pub struct Customer {
    pub id: i64,
    pub name: String,
    pub hourly_rate_cents: i64,
}

impl From<customers::Customer> for Customer {
    fn from(customer: customers::Customer) -> Self {
        Self {
            id: customer.id,
            name: customer.name,
            hourly_rate_cents: customer.hourly_rate_cents,
        }
    }
}

#[derive(Debug, Serialize, Deserialize, Validate, Schema)]
pub struct NewEntry {
    pub customer_id: i64,
    #[validate(length(min = 1, max = 100))]
    pub person: String,
    pub day: NaiveDate,
    #[validate(range(min = 1, max = 1440))]
    pub minutes: i64,
    #[validate(length(max = 500))]
    pub note: String,
}

#[derive(Debug, Serialize, Deserialize, Schema)]
pub struct Entry {
    pub id: i64,
    pub customer_id: i64,
    pub person: String,
    pub day: NaiveDate,
    pub minutes: i64,
    pub note: String,
    pub billed: bool,
}

impl From<timesheets::Entry> for Entry {
    fn from(entry: timesheets::Entry) -> Self {
        Self {
            id: entry.id,
            customer_id: entry.customer_id,
            person: entry.person,
            day: entry.day,
            minutes: entry.minutes,
            note: entry.note,
            billed: entry.billed,
        }
    }
}

#[derive(Debug, Serialize, Deserialize, Schema)]
pub struct Invoice {
    pub id: i64,
    pub customer_id: i64,
    pub month: String,
    pub minutes: i64,
    pub amount_cents: i64,
}

impl From<invoicing::Invoice> for Invoice {
    fn from(invoice: invoicing::Invoice) -> Self {
        Self {
            id: invoice.id,
            customer_id: invoice.customer_id,
            month: invoice.month,
            minutes: invoice.minutes,
            amount_cents: invoice.amount_cents,
        }
    }
}

#[get("/customers")]
async fn list_customers(customers: Arc<dyn Customers>) -> Result<Json<Vec<Customer>>> {
    let all = customers.all().await?;
    Ok(Json(all.into_iter().map(Customer::from).collect()))
}

#[post("/customers")]
async fn add_customer(
    customers: Arc<dyn Customers>,
    Valid(new): Valid<Json<NewCustomer>>,
) -> Result<Created<Customer>> {
    let customer = customers::Customer {
        id: 0,
        name: new.name,
        hourly_rate_cents: new.hourly_rate_cents,
    };
    Ok(Created::new(customers.insert(customer).await?.into()))
}

#[get("/entries")]
async fn list_entries(
    timesheets: Arc<Timesheets>,
    Query(page): Query<Page>,
) -> Result<Json<Slice<Entry>>> {
    Ok(Json(timesheets.list(page).await?.map(Entry::from)))
}

/// Writes down some work for a customer.
#[post("/entries")]
async fn add_entry(
    timesheets: Arc<Timesheets>,
    Valid(new): Valid<Json<NewEntry>>,
) -> Result<Created<Entry>> {
    let work = Work {
        customer_id: new.customer_id,
        person: new.person,
        day: new.day,
        minutes: new.minutes,
        note: new.note,
    };
    Ok(Created::new(timesheets.register(work).await?.into()))
}

fn month(text: &str) -> Result<Month> {
    text.parse()
        .map_err(|_| AppError::public_validation("write a month as 2026-11"))
}

#[get("/invoices/{month}")]
async fn list_invoices(
    billing: Arc<Billing>,
    Path(text): Path<String>,
) -> Result<Json<Vec<Invoice>>> {
    let invoices = billing.of_month(month(&text)?).await?;
    Ok(Json(invoices.into_iter().map(Invoice::from).collect()))
}

/// Writes the invoices of a month. The program `invoicer` does the same.
#[post("/invoices/{month}")]
async fn write_invoices(
    billing: Arc<Billing>,
    Path(text): Path<String>,
) -> Result<Json<Vec<Invoice>>> {
    let invoices = billing.invoice(month(&text)?).await?;
    Ok(Json(invoices.into_iter().map(Invoice::from).collect()))
}
