use std::{borrow::Cow, collections::BTreeMap};

use sqlx::{
    migrate::{Migration, MigrationType, Migrator},
    Pool, SqlSafeStr,
};

use crate::{
    driver::Driver,
    query::{fetch_all, fetch_scalar, Bindings},
    DataError, Db, FromQuery,
};

/// The SQL files compiled into the application.
#[derive(Debug)]
pub struct Migrations(Migrator);

/// What the database is missing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MigrationStatus {
    /// The numbers of those that have not run.
    pub pending: Vec<i64>,
    /// Applied files that were edited afterwards.
    pub changed: Vec<i64>,
}

impl Migrations {
    /// Version, description and SQL of each file.
    pub fn new(files: &[(i64, &'static str, &'static str)]) -> Self {
        Self(Migrator::with_migrations(
            files
                .iter()
                .map(|(version, description, sql)| {
                    let no_transaction = sql.trim_start().starts_with("-- no-transaction");
                    Migration::new(
                        *version,
                        Cow::Borrowed(*description),
                        MigrationType::Simple,
                        SqlSafeStr::into_sql_str(*sql),
                        no_transaction,
                    )
                })
                .collect(),
        ))
    }

    /// Runs what is missing. A lock in the database lets one instance work
    /// while others that start at the same time wait.
    pub async fn run<D: Driver>(&self, pool: &Pool<D>) -> Result<(), DataError> {
        D::migrate(pool, &self.0)
            .await
            .map_err(DataError::Migration)
    }

    /// Version and description of each file.
    pub fn files(&self) -> impl Iterator<Item = (i64, &str)> {
        self.0
            .iter()
            .map(|migration| (migration.version, &*migration.description))
    }

    /// Deletes every table with its content, and runs all files again.
    pub async fn reset<D: Driver>(&self, pool: &Pool<D>) -> Result<(), DataError> {
        let mut connection = pool.acquire().await?;
        D::clear(&mut connection).await?;
        drop(connection);
        self.run(pool).await
    }

    /// Compares the files with what the database has run.
    pub async fn status<D: Driver>(&self, pool: &Pool<D>) -> Result<MigrationStatus, DataError>
    where
        i64: FromQuery<D>,
        AppliedMigration: FromQuery<D>,
    {
        let database = Db::new(pool.clone());
        let tables: i64 = fetch_scalar(
            &database,
            D::FIND_MIGRATIONS.into_sql_str(),
            Bindings::default(),
        )
        .await?;
        let applied: BTreeMap<i64, Vec<u8>> = if tables > 0 {
            let sql = "select version, checksum from _sqlx_migrations where success";
            fetch_all::<AppliedMigration, D>(&database, sql.into_sql_str(), Bindings::default())
                .await?
                .into_iter()
                .map(|applied| (applied.version, applied.checksum))
                .collect()
        } else {
            BTreeMap::new()
        };
        let mut status = MigrationStatus::default();
        for migration in self.0.iter() {
            match applied.get(&migration.version) {
                None => status.pending.push(migration.version),
                Some(checksum) if checksum[..] != migration.checksum[..] => {
                    status.changed.push(migration.version);
                }
                Some(_) => {}
            }
        }
        Ok(status)
    }

    /// Fails with a clear text when the schema is older than the application.
    pub async fn require_current<D: Driver>(&self, pool: &Pool<D>) -> Result<(), DataError>
    where
        i64: FromQuery<D>,
        AppliedMigration: FromQuery<D>,
    {
        let status = self.status(pool).await?;
        if !status.changed.is_empty() {
            return Err(DataError::Schema(format!(
                "applied migrations were edited: {:?}",
                status.changed
            )));
        }
        if !status.pending.is_empty() {
            return Err(DataError::Schema(format!(
                "migrations {:?} have not run; run them with `<application> migrate`, or set `data.migrate: true` to run them at startup",
                status.pending
            )));
        }
        Ok(())
    }
}

#[doc(hidden)]
#[derive(Debug)]
pub struct AppliedMigration {
    version: i64,
    checksum: Vec<u8>,
}

impl<D: Driver> FromQuery<D> for AppliedMigration
where
    i64: sqlx::Type<D> + for<'r> sqlx::Decode<'r, D>,
    Vec<u8>: sqlx::Type<D> + for<'r> sqlx::Decode<'r, D>,
{
    fn from_query(row: &D::Row) -> Result<Self, sqlx::Error> {
        Ok(Self {
            version: D::column(row, "version")?,
            checksum: D::column(row, "checksum")?,
        })
    }
}
