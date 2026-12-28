//! Databases for Scafra applications: PostgreSQL, MySQL and SQLite.
//!
//! `#[repository]` writes the SQL for the common operations, `#[query]` runs
//! your own, and `#[transactional]` gives several calls one outcome. Everything
//! is built on SQLx, and [`Db::acquire`] gives access to it directly.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod crud;
mod db;
mod driver;
mod entity;
mod error;
mod factory;
mod migrations;
mod portable;
mod query;
mod record;
mod relations;
#[cfg(feature = "seaorm")]
mod seaorm;
mod search;
mod tables;
mod tenant;
mod transaction;
mod unit;
mod vector;
mod warm;

#[doc(hidden)]
pub use async_trait::async_trait;
#[cfg(feature = "chrono")]
pub use chrono;
pub use crud::{Crud, Page, Slice};
pub use db::{Db, Lease, PoolOptions};
pub use driver::{DefaultDriver, Dialect, Driver};
pub use entity::{BelongsTo, Entity, EntityField, FieldRole, FromQuery, SearchColumn};
pub use error::DataError;
pub use factory::Factory;
pub use migrations::{MigrationStatus, Migrations};
pub use portable::{Fields, Statement, Value};
pub use record::{record_queries, RecordedQuery};
pub use relations::{Children, ChildrenOf};
#[cfg(feature = "decimal")]
pub use rust_decimal::{self, Decimal};
pub use search::{Operator, Search, SearchError};
pub use sqlx;
#[cfg(feature = "mysql")]
pub use sqlx::{MySql, MySqlPool};
#[cfg(feature = "postgres")]
pub use sqlx::{PgPool, Postgres};
#[cfg(feature = "sqlite")]
pub use sqlx::{Sqlite, SqlitePool};
pub use tables::{describe_tables, DescribedColumn};
pub use tenant::{InvalidTenant, Tenant};
pub use transaction::{Access, Isolation, TransactionOptions};
pub use unit::{after_commit, in_transaction, nested, unit_of_work, unit_of_work_with, Tx};
#[cfg(feature = "uuid")]
pub use uuid;
pub use vector::Vector;

/// The pool behind [`Db`].
pub type DefaultPool = sqlx::Pool<DefaultDriver>;

/// Used by generated code.
#[doc(hidden)]
pub mod __private {
    #[cfg(feature = "seaorm")]
    pub use crate::seaorm::carry;
    pub use crate::{
        crud::operations,
        driver::trusted,
        entity::{require_columns, Statements, Stored},
        error::log_error_detail,
        query::*,
        relations::children_of,
        search::{read_value, WrongValue},
        tenant::{current_tenant, require_tenant, TenantOfRequest},
    };
    pub use sqlx::{encode::IsNull, error::BoxDynError, Decode, Encode, Type};
}
