//! Runs statements for generated repositories.

use sqlx::{Encode, SqlStr, Type};

use crate::{
    driver::{BoxFuture, DefaultDriver, Dialect, Driver},
    record::Measure,
    unit::current_unit,
    DataError, Db, FromQuery,
};

/// Values for the parameters of a statement.
pub struct Bindings<D: Driver = DefaultDriver>(pub D::Arguments);

impl<D: Driver> Default for Bindings<D> {
    fn default() -> Self {
        Self(D::Arguments::default())
    }
}

impl<D: Driver> Bindings<D> {
    /// `false` when the statement refers to values by number, so a value that
    /// is used twice is only added once.
    pub const POSITIONAL: bool = matches!(D::DIALECT, Dialect::MySql);

    /// Adds the next value.
    pub fn add<'q, T>(&mut self, value: T) -> Result<(), DataError>
    where
        T: Encode<'q, D> + Type<D>,
    {
        D::bind(&mut self.0, value).map_err(encode)
    }
}

/// One statement in the two ways that databases write parameters.
#[derive(Debug, Clone, Copy)]
pub struct Sql {
    /// With `$1`, for PostgreSQL and SQLite.
    pub numbered: &'static str,
    /// With `?`, for MySQL.
    pub positional: &'static str,
}

impl Sql {
    /// The text for this database.
    pub fn of<D: Driver>(self) -> SqlStr {
        sqlx::SqlSafeStr::into_sql_str(if Bindings::<D>::POSITIONAL {
            self.positional
        } else {
            self.numbered
        })
    }
}

pub(crate) fn encode(error: sqlx::error::BoxDynError) -> DataError {
    DataError::Database(sqlx::Error::Encode(error))
}

/// PostgreSQL ends a transaction at the first error. A later commit would
/// answer without an error and save nothing, so the unit remembers it. The
/// other databases go on, but half of the work is not what was asked for.
pub(crate) fn failed(error: sqlx::Error) -> DataError {
    if let Some(unit) = current_unit() {
        unit.mark_failed();
    }
    error.into()
}

/// Runs a query and returns every row.
pub async fn fetch_all<T: FromQuery<D>, D: Driver>(
    db: &Db<D>,
    sql: SqlStr,
    bindings: Bindings<D>,
) -> Result<Vec<T>, DataError> {
    let rows = {
        let mut connection = db.lease().await?;
        let measure = Measure::start(db, &sql);
        let result = D::fetch_all(&mut connection, sql, bindings.0).await;
        connection.end(&result);
        measure.end(result).map_err(failed)?
    };
    rows.iter()
        .map(|row| T::from_query(row).map_err(DataError::from))
        .collect()
}

/// Runs a query and returns the first row, or `None`.
pub async fn fetch_optional<T: FromQuery<D>, D: Driver>(
    db: &Db<D>,
    sql: SqlStr,
    bindings: Bindings<D>,
) -> Result<Option<T>, DataError> {
    let row = {
        let mut connection = db.lease().await?;
        let measure = Measure::start(db, &sql);
        let result = D::fetch_optional(&mut connection, sql, bindings.0).await;
        connection.end(&result);
        measure.end(result).map_err(failed)?
    };
    row.map(|row| T::from_query(&row).map_err(DataError::from))
        .transpose()
}

/// Exactly one row.
pub async fn fetch_scalar<T: FromQuery<D>, D: Driver>(
    db: &Db<D>,
    sql: SqlStr,
    bindings: Bindings<D>,
) -> Result<T, DataError> {
    fetch_optional(db, sql, bindings)
        .await?
        .ok_or(DataError::NotFound)
}

/// The number of changed rows.
pub async fn execute<D: Driver>(
    db: &Db<D>,
    sql: SqlStr,
    bindings: Bindings<D>,
) -> Result<u64, DataError> {
    let mut connection = db.lease().await?;
    let measure = Measure::start(db, &sql);
    let result = D::execute(&mut connection, sql, bindings.0).await;
    connection.end(&result);
    measure.end(result).map_err(failed)
}

/// Runs one statement of another library on the connection of the current
/// transaction, with the same measurements as those of a repository. The outer
/// error is about the connection.
pub async fn run_foreign<D: Driver, T>(
    db: &Db<D>,
    sql: &SqlStr,
    work: impl for<'c> FnOnce(&'c mut D::Connection) -> BoxFuture<'c, Result<T, sqlx::Error>>,
) -> Result<Result<T, sqlx::Error>, DataError> {
    let mut connection = db.lease().await?;
    let measure = Measure::start(db, sql);
    let result = measure.end(work(&mut connection).await);
    connection.end(&result);
    if result.is_err() {
        if let Some(unit) = current_unit() {
            unit.mark_failed();
        }
    }
    Ok(result)
}
