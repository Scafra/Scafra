//! Orders with PostgreSQL, validation, transactions and tests.

mod notifications;
mod orders;

use scafra::prelude::*;

/// Shows that the application runs.
#[public]
#[get("/")]
async fn index() -> &'static str {
    "Orders"
}

#[scafra::main]
async fn main() {}

#[cfg(test)]
mod tests;
