//! The same modules in a terminal, without a web server.

use invoicing::{Billing, Month};
use scafra::prelude::*;

/// `invoicer 2026-11` writes the invoices of a month.
#[scafra::main(cli)]
async fn main(billing: Arc<Billing>) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let month = scafra::arguments()
        .get(1)
        .ok_or("which month? For example: invoicer 2026-11")?
        .parse::<Month>()?;
    let invoices = billing.invoice(month).await?;
    for invoice in &invoices {
        println!(
            "invoice {}: customer {}, {} minutes, {}.{:02} kr.",
            invoice.id,
            invoice.customer_id,
            invoice.minutes,
            invoice.amount_cents / 100,
            invoice.amount_cents % 100
        );
    }
    println!("{} written for {month}", invoices.len());
    Ok(())
}
