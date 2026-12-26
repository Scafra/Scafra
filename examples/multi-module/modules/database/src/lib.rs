//! The connection that all modules share.
//!
//! The migrations are here and not in a program, so every program has the same
//! tables, and so has every test.

use scafra::{data::Databases, prelude::*};

/// Used instead of the database that Scafra would open by itself. Its address
/// is `data.databases.hours.url`.
#[provides]
pub async fn database(databases: Databases) -> Result<Db, DataError> {
    databases
        .open_with("hours", &scafra::migrations!("migrations"))
        .await
}

scafra::module!();
