//! Statements that are written once for every database.

use sqlx::SqlStr;

use crate::{
    driver::{trusted, Dialect, Driver},
    query::{encode, failed},
    record::Measure,
    DataError, Db, Lease,
};

/// What a [`Statement`] can hold.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Value {
    /// A whole number.
    Integer(Option<i64>),
    /// A text.
    Text(Option<String>),
    /// Bytes.
    Bytes(Option<Vec<u8>>),
}

macro_rules! values {
    ($($kind:ident: $($ty:ty),*;)*) => {$($(
        impl From<$ty> for Value {
            fn from(value: $ty) -> Self {
                Self::$kind(Some(value.into()))
            }
        }

        impl From<Option<$ty>> for Value {
            fn from(value: Option<$ty>) -> Self {
                Self::$kind(value.map(Into::into))
            }
        }
    )*)*};
}

values! {
    Integer: i64, i32, u32;
    Text: String, &str;
    Bytes: Vec<u8>, &[u8];
}

/// SQL with `?` for each value, made by [`Db::statement`].
#[must_use]
pub struct Statement<'a, D: Driver> {
    database: &'a Db<D>,
    sql: String,
    values: D::Arguments,
    error: Option<DataError>,
    independent: bool,
}

/// One row from a [`Statement`].
pub struct Fields<D: Driver>(D::Row);

impl<D: Driver> Fields<D> {
    /// A whole number that is always there.
    pub fn integer(&self, name: &str) -> Result<i64, DataError> {
        self.optional_integer(name)?.ok_or_else(|| missing(name))
    }

    /// A whole number that can be missing.
    pub fn optional_integer(&self, name: &str) -> Result<Option<i64>, DataError> {
        Ok(D::read_integer(&self.0, name)?)
    }

    /// A text that is always there.
    pub fn text(&self, name: &str) -> Result<String, DataError> {
        self.optional_text(name)?.ok_or_else(|| missing(name))
    }

    /// A text that can be missing.
    pub fn optional_text(&self, name: &str) -> Result<Option<String>, DataError> {
        Ok(D::read_text(&self.0, name)?)
    }

    /// Bytes that are always there.
    pub fn bytes(&self, name: &str) -> Result<Vec<u8>, DataError> {
        D::read_bytes(&self.0, name)?.ok_or_else(|| missing(name))
    }
}

fn missing(name: &str) -> DataError {
    sqlx::Error::ColumnNotFound(name.to_owned()).into()
}

impl<D: Driver> Db<D> {
    /// A statement that works on every database, for libraries and for tables
    /// that no entity describes. Write `?` for each value, and never put a
    /// value into the text.
    pub fn statement(&self, sql: impl Into<String>) -> Statement<'_, D> {
        Statement {
            database: self,
            sql: sql.into(),
            values: D::Arguments::default(),
            error: None,
            independent: false,
        }
    }

    /// Adds a row unless one with the same key is there. Answers with the
    /// number of rows that were added.
    pub fn insert_if_missing(&self, table: &str, columns: &str, values: &str) -> Statement<'_, D> {
        self.statement(match D::DIALECT {
            Dialect::MySql => format!("insert ignore into {table} ({columns}) values ({values})"),
            Dialect::Postgres | Dialect::Sqlite => {
                format!("insert into {table} ({columns}) values ({values}) on conflict do nothing")
            }
        })
    }

    /// The SQL that this database speaks.
    pub fn dialect(&self) -> Dialect {
        D::DIALECT
    }

    /// Makes a table that belongs to a library, or fails with a clear text when
    /// `create` is `false` and it is missing. `definition` starts with
    /// `create table if not exists`.
    pub async fn library_table(
        &self,
        table: &str,
        definition: &str,
        create: bool,
    ) -> Result<(), DataError> {
        let exists = || async {
            self.statement(format!("select 1 from {table} where 1 = 0"))
                .independent()
                .fetch_all()
                .await
                .is_ok()
        };
        if exists().await {
            return Ok(());
        }
        if !create {
            return Err(DataError::Schema(format!(
                "the table `{table}` is missing; make it with `<application> migrate`, or set `data.migrate: true` to make it at startup"
            )));
        }
        for statement in definition.split(';').filter(|part| !part.trim().is_empty()) {
            if let Err(error) = self.statement(statement).independent().execute().await {
                // Two instances that start together can both try.
                return if exists().await { Ok(()) } else { Err(error) };
            }
        }
        Ok(())
    }
}

impl<D: Driver> Statement<'_, D> {
    /// The value for the next `?`.
    pub fn bind(mut self, value: impl Into<Value>) -> Self {
        if let Err(error) = D::bind_value(&mut self.values, value.into()) {
            self.error.get_or_insert(encode(error));
        }
        self
    }

    /// Runs outside the current transaction, so it is kept when the
    /// transaction is rolled back.
    pub fn independent(mut self) -> Self {
        self.independent = true;
        self
    }

    /// The number of rows that were changed.
    pub async fn execute(self) -> Result<u64, DataError> {
        let independent = self.independent;
        let db = self.database;
        let (mut connection, sql, values) = self.open().await?;
        let measure = Measure::start(db, &sql);
        let result = D::execute(&mut connection, sql, values).await;
        measure
            .end(result)
            .map_err(|error| failure(error, independent))
    }

    /// Every row.
    pub async fn fetch_all(self) -> Result<Vec<Fields<D>>, DataError> {
        let independent = self.independent;
        let db = self.database;
        let (mut connection, sql, values) = self.open().await?;
        let measure = Measure::start(db, &sql);
        let result = D::fetch_all(&mut connection, sql, values).await;
        let rows = measure
            .end(result)
            .map_err(|error| failure(error, independent))?;
        Ok(rows.into_iter().map(Fields).collect())
    }

    /// The first row, or `None`.
    pub async fn fetch_optional(self) -> Result<Option<Fields<D>>, DataError> {
        Ok(self.fetch_all().await?.into_iter().next())
    }

    async fn open(self) -> Result<(Lease<D>, SqlStr, D::Arguments), DataError> {
        if let Some(error) = self.error {
            return Err(error);
        }
        let connection = if self.independent {
            self.database.lease_outside().await?
        } else {
            self.database.lease_shared().await?
        };
        let sql = trusted(numbered(self.sql, D::DIALECT));
        Ok((connection, sql, self.values))
    }
}

fn failure(error: sqlx::Error, independent: bool) -> DataError {
    if independent {
        error.into()
    } else {
        failed(error)
    }
}

/// PostgreSQL writes `$1`, `$2` and so on.
fn numbered(sql: String, dialect: Dialect) -> String {
    if dialect != Dialect::Postgres {
        return sql;
    }
    let mut output = String::with_capacity(sql.len() + 8);
    let mut position = 0;
    let mut quoted = false;
    for character in sql.chars() {
        match character {
            '\'' => quoted = !quoted,
            '?' if !quoted => {
                position += 1;
                output.push_str(&dialect.parameter(position));
                continue;
            }
            _ => {}
        }
        output.push(character);
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_numbered_for_postgres_only() {
        let sql = "select '?' from t where a = ? and b = ?".to_owned();
        assert_eq!(
            numbered(sql.clone(), Dialect::Postgres),
            "select '?' from t where a = $1 and b = $2"
        );
        assert_eq!(numbered(sql.clone(), Dialect::MySql), sql);
    }
}
