#![forbid(unsafe_code)]
#![warn(missing_docs)]
//! SeaORM in Scafra applications.
//!
//! [`Orm`] is the database for SeaORM. It has the pool, the settings and the
//! transactions of the application, so a function can use entities of SeaORM
//! and a `#[repository]` with one outcome:
//!
//! ```ignore
//! use scafra_data_seaorm::Orm;
//! use sea_orm::{ActiveModelTrait, EntityTrait, Set};
//!
//! #[service]
//! pub struct Cakes {
//!     orm: Orm,
//!     orders: Arc<dyn Orders>,
//! }
//!
//! impl Cakes {
//!     #[transactional]
//!     pub async fn sell(&self, cake: i64, order: Order) -> Result<(), DataError> {
//!         let cake = cake::Entity::find_by_id(cake).one(&self.orm).await?;
//!         let mut cake = cake.ok_or(DataError::NotFound)?.into_active_model();
//!         cake.sold = Set(true);
//!         cake.update(&self.orm).await?;
//!         self.orders.insert(order).await?;
//!         Ok(())
//!     }
//! }
//! ```
//!
//! `?` turns the errors of SeaORM into `DataError`, which gives the same
//! responses as for repositories. Statements of SeaORM are in traces, metrics,
//! the Dev UI and `record_queries`.
//!
//! [`Orm`] does not begin transactions: `#[transactional]` does. SeaORM writes
//! its own SQL, so the `#[tenant]` of an entity does not limit its rows. With
//! a schema or a database for each tenant they are separate here too.
//!
//! Select the same database as in `scafra`: `postgres`, `mysql` or `sqlite`.

use scafra::data::{sqlx, DefaultDriver, Driver};
use scafra::prelude::*;
pub use sea_orm;

/// The database of the application for SeaORM. Take it in a component, and
/// give it where SeaORM wants a connection.
#[derive(Debug)]
pub struct Orm<D: Driver = DefaultDriver>(Db<D>);

impl<D: Driver> Clone for Orm<D> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<D: Driver> Orm<D> {
    /// For a database that is not the default one of the application.
    pub fn new(db: Db<D>) -> Self {
        Self(db)
    }

    /// The database without SeaORM. Both use the same transaction.
    pub fn db(&self) -> &Db<D> {
        &self.0
    }
}

impl<D: Driver> From<Db<D>> for Orm<D> {
    fn from(db: Db<D>) -> Self {
        Self(db)
    }
}

/// Used unless the application provides its own.
#[provides(default)]
pub fn orm(db: Db) -> Orm {
    Orm(db)
}

scafra::module!();

macro_rules! connect {
    ($driver:ty, $backend:ident) => {
        const _: () = {
            use scafra_data::__private::{carry, run_foreign, trusted};
            use sea_orm::{
                ConnectionTrait, DbBackend, DbErr, ExecResult, QueryResult, RuntimeErr, Statement,
            };
            use sea_query_sqlx::SqlxValues;

            fn values(values: Option<sea_orm::Values>) -> SqlxValues {
                SqlxValues(values.unwrap_or_else(|| sea_orm::Values(Vec::new())))
            }

            #[async_trait::async_trait]
            impl ConnectionTrait for Orm<$driver> {
                fn get_database_backend(&self) -> DbBackend {
                    DbBackend::$backend
                }

                async fn execute_raw(&self, statement: Statement) -> Result<ExecResult, DbErr> {
                    let sql = trusted(statement.sql);
                    let text = sql.clone();
                    let query = sqlx::query_with::<$driver, _>(text, values(statement.values));
                    run_foreign(&self.0, &sql, |connection| {
                        Box::pin(query.execute(connection))
                    })
                    .await
                    .map_err(carry)?
                    .map(Into::into)
                    .map_err(|error| DbErr::Exec(RuntimeErr::SqlxError(error.into())))
                }

                async fn execute_unprepared(&self, sql: &str) -> Result<ExecResult, DbErr> {
                    let sql = trusted(sql.to_owned());
                    let query = sqlx::raw_sql(sql.clone());
                    run_foreign::<$driver, _>(&self.0, &sql, |connection| {
                        Box::pin(query.execute(connection))
                    })
                    .await
                    .map_err(carry)?
                    .map(Into::into)
                    .map_err(|error| DbErr::Exec(RuntimeErr::SqlxError(error.into())))
                }

                async fn query_one_raw(
                    &self,
                    statement: Statement,
                ) -> Result<Option<QueryResult>, DbErr> {
                    let sql = trusted(statement.sql);
                    let text = sql.clone();
                    let query = sqlx::query_with::<$driver, _>(text, values(statement.values));
                    run_foreign(&self.0, &sql, |connection| {
                        Box::pin(query.fetch_optional(connection))
                    })
                    .await
                    .map_err(carry)?
                    .map(|row| row.map(Into::into))
                    .map_err(|error| DbErr::Query(RuntimeErr::SqlxError(error.into())))
                }

                async fn query_all_raw(
                    &self,
                    statement: Statement,
                ) -> Result<Vec<QueryResult>, DbErr> {
                    let sql = trusted(statement.sql);
                    let text = sql.clone();
                    let query = sqlx::query_with::<$driver, _>(text, values(statement.values));
                    run_foreign(&self.0, &sql, |connection| {
                        Box::pin(query.fetch_all(connection))
                    })
                    .await
                    .map_err(carry)?
                    .map(|rows| rows.into_iter().map(Into::into).collect())
                    .map_err(|error| DbErr::Query(RuntimeErr::SqlxError(error.into())))
                }
            }
        };
    };
}

#[cfg(feature = "postgres")]
connect!(sqlx::Postgres, Postgres);
#[cfg(feature = "mysql")]
connect!(sqlx::MySql, MySql);
#[cfg(feature = "sqlite")]
connect!(sqlx::Sqlite, Sqlite);
