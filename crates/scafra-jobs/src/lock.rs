//! One run at a time across every instance of an application.

use std::time::Duration;

use scafra_core::BoxError;

/// Why a lock could not be asked for.
pub type LockError = BoxError;

/// What an instance asks for before it runs a job.
#[derive(Debug, Clone, Copy)]
pub struct Claim<'a> {
    /// The name of the job.
    pub job: &'a str,
    /// The time the run was planned for, in milliseconds since 1970. Every
    /// instance plans the same times, so only the first one gets each.
    pub slot: i64,
    /// The time now, in milliseconds since 1970.
    pub now: i64,
    /// An instance that stops without a word holds the lock this long.
    pub lease: Duration,
    /// Tells the instances apart.
    pub instance: &'a str,
}

impl Claim<'_> {
    /// When the claim ends, in milliseconds since 1970.
    pub fn until(&self) -> i64 {
        self.now
            .saturating_add(i64::try_from(self.lease.as_millis()).unwrap_or(i64::MAX))
    }
}

/// Where instances agree on who runs a job.
///
/// The database of the application is used when it has one. A provider of
/// `Arc<dyn JobLock>` in the application replaces it.
#[async_trait::async_trait]
pub trait JobLock: Send + Sync {
    /// `true` when this instance is to run the job. No other instance gets the
    /// same slot, and none gets a later one until the lock is released or has
    /// run out.
    async fn claim(&self, claim: Claim<'_>) -> Result<bool, LockError>;

    /// Keeps the lock during a long run.
    async fn extend(&self, claim: Claim<'_>) -> Result<(), LockError>;

    /// Gives the lock back. No instance gets a slot before `not_before`.
    async fn release(&self, job: &str, instance: &str, not_before: i64) -> Result<(), LockError>;

    /// The first slot that nobody has run, when the job has run before.
    async fn not_before(&self, job: &str) -> Result<Option<i64>, LockError>;
}

#[cfg(feature = "data")]
pub use data::{DatabaseLock, TABLE};

#[cfg(feature = "data")]
mod data {
    use scafra_data::{Db, Driver};

    use super::{Claim, JobLock, LockError};

    /// The statement that makes the table, for every database.
    pub const TABLE: &str = "create table if not exists scafra_jobs (
    name varchar(200) not null primary key,
    not_before bigint not null,
    locked_until bigint not null,
    locked_by varchar(100) not null
)";

    /// Uses the table `scafra_jobs`.
    pub struct DatabaseLock<D: Driver>(Db<D>);

    impl<D: Driver> DatabaseLock<D> {
        /// Keeps the locks in the table `scafra_locks`.
        pub fn new(database: Db<D>) -> Self {
            Self(database)
        }
    }

    #[async_trait::async_trait]
    impl<D: Driver> JobLock for DatabaseLock<D> {
        async fn claim(&self, claim: Claim<'_>) -> Result<bool, LockError> {
            let free = "update scafra_jobs set not_before = ?, locked_until = ?, locked_by = ? \
                        where name = ? and not_before <= ? and locked_until <= ?";
            let arguments = || {
                self.0
                    .statement(free)
                    .bind(claim.slot.saturating_add(1))
                    .bind(claim.until())
                    .bind(claim.instance)
                    .bind(claim.job)
                    .bind(claim.slot)
                    .bind(claim.now)
            };
            if arguments().execute().await? == 1 {
                return Ok(true);
            }
            // The first time, the row is missing. Every instance can add it.
            let added = self
                .0
                .insert_if_missing(
                    "scafra_jobs",
                    "name, not_before, locked_until, locked_by",
                    "?, 0, 0, ''",
                )
                .bind(claim.job)
                .execute()
                .await?;
            Ok(added == 1 && arguments().execute().await? == 1)
        }

        async fn extend(&self, claim: Claim<'_>) -> Result<(), LockError> {
            self.0
                .statement(
                    "update scafra_jobs set locked_until = ? where name = ? and locked_by = ?",
                )
                .bind(claim.until())
                .bind(claim.job)
                .bind(claim.instance)
                .execute()
                .await?;
            Ok(())
        }

        async fn release(
            &self,
            job: &str,
            instance: &str,
            not_before: i64,
        ) -> Result<(), LockError> {
            self.0
                .statement(
                    "update scafra_jobs set locked_until = 0, not_before = ? \
                     where name = ? and locked_by = ?",
                )
                .bind(not_before)
                .bind(job)
                .bind(instance)
                .execute()
                .await?;
            Ok(())
        }

        async fn not_before(&self, job: &str) -> Result<Option<i64>, LockError> {
            let row = self
                .0
                .statement("select not_before from scafra_jobs where name = ?")
                .bind(job)
                .fetch_optional()
                .await?;
            Ok(row.map(|row| row.integer("not_before")).transpose()?)
        }
    }
}
