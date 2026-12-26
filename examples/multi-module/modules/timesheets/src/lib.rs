//! Who worked for how long.

use customers::Customers;
use scafra::{data::chrono::NaiveDate, prelude::*};

#[derive(Debug, Clone, PartialEq, Entity)]
#[entity(table = "entries", migrations = "../database/migrations")]
pub struct Entry {
    #[id]
    pub id: i64,
    pub customer_id: i64,
    pub person: String,
    pub day: NaiveDate,
    pub minutes: i64,
    pub note: String,
    pub billed: bool,
}

#[repository(migrations = "../database/migrations")]
pub trait Entries: Crud<Entry, i64> {
    #[query(
        "select * from entries
         where customer_id = :customer and day >= :from and day < :until and billed = false
         order by day, id"
    )]
    async fn unbilled(
        &self,
        customer: i64,
        from: NaiveDate,
        until: NaiveDate,
    ) -> Result<Vec<Entry>, DataError>;

    #[query("update entries set billed = true where id = :id and billed = false")]
    async fn mark_billed(&self, id: i64) -> Result<u64, DataError>;
}

pub struct Work {
    pub customer_id: i64,
    pub person: String,
    pub day: NaiveDate,
    pub minutes: i64,
    pub note: String,
}

/// What other modules and the programs use. `Entries` is for this module, but
/// Scafra has to see it.
#[service]
pub struct Timesheets {
    entries: Arc<dyn Entries>,
    customers: Arc<dyn Customers>,
}

impl Timesheets {
    pub async fn register(&self, work: Work) -> Result<Entry, DataError> {
        let customer = self.customers.get(&work.customer_id).await?;
        let entry = Entry {
            id: 0,
            customer_id: customer.id,
            person: work.person,
            day: work.day,
            minutes: work.minutes,
            note: work.note,
            billed: false,
        };
        self.entries.insert(entry).await
    }

    pub async fn list(&self, page: Page) -> Result<Slice<Entry>, DataError> {
        self.entries.list(page).await
    }

    /// The work from `from` until the day before `until` that nobody was
    /// invoiced for.
    pub async fn unbilled(
        &self,
        customer: i64,
        from: NaiveDate,
        until: NaiveDate,
    ) -> Result<Vec<Entry>, DataError> {
        self.entries.unbilled(customer, from, until).await
    }

    /// Fails when somebody else did it first, which undoes the transaction of
    /// the caller.
    pub async fn mark_billed(&self, entries: &[Entry]) -> Result<(), DataError> {
        for entry in entries {
            if self.entries.mark_billed(entry.id).await? == 0 {
                return Err(DataError::Stale);
            }
        }
        Ok(())
    }
}

scafra::module!();
