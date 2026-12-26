//! What people have to pay.

scafra::boundary!();

pub mod ledger;
pub mod routes;

pub use ledger::Invoice;
#[cfg(test)]
pub use ledger::Invoices;

/// An invoice was not paid in time.
#[derive(Clone)]
pub struct PaymentOverdue {
    pub invoice: Invoice,
}
