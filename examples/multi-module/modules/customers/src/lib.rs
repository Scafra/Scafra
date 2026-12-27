//! Who the work is for.

use scafra::prelude::*;

#[derive(Debug, Clone, PartialEq, Entity)]
#[entity(table = "customers", migrations = "../database/migrations")]
pub struct Customer {
    #[id]
    pub id: i64,
    pub name: String,
    pub hourly_rate_cents: i64,
}

#[repository(migrations = "../database/migrations")]
pub trait Customers: Crud<Customer, i64> {
    #[query("select * from customers order by name")]
    async fn all(&self) -> Result<Vec<Customer>, DataError>;
}

scafra::module!();
