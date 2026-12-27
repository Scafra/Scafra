//! What a database holds already, for `scafra db import`.

use sqlx::Pool;

use crate::{DataError, Driver};

/// A column as the database describes it.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DescribedColumn {
    /// The table.
    pub table: String,
    /// The name of the column.
    pub name: String,
    /// The short name of the type, such as `int8`, `varchar` or `integer`.
    pub kind: String,
    /// The type as it is written in a statement.
    pub written: String,
    /// Whether the value can be missing.
    pub nullable: bool,
    /// `auto` for a number that the database chooses, `default`, `generated`
    /// for a column that nobody can write, or nothing.
    pub origin: String,
    /// The place in the primary key, from 1. 0 for other columns.
    pub key: u32,
    /// `table.column` that the column refers to, or nothing.
    pub parent: String,
    /// The values of an enum, as a list in JSON.
    pub choices: String,
}

/// Every column of every table, in order. Nothing is changed.
pub async fn describe_tables<D: Driver>(pool: &Pool<D>) -> Result<Vec<DescribedColumn>, DataError>
where
    String: sqlx::Type<D> + for<'r> sqlx::Decode<'r, D>,
{
    let mut connection = pool.acquire().await?;
    let sql = sqlx::SqlStr::from_static(D::COLUMNS);
    let rows = D::fetch_all(&mut connection, sql, D::Arguments::default()).await?;
    rows.iter()
        .map(|row| {
            let text = |name: &str| D::column::<String>(row, name);
            Ok(DescribedColumn {
                table: text("table_name")?,
                name: text("column_name")?,
                kind: text("kind")?,
                written: text("written")?,
                nullable: text("nullable")? == "yes",
                origin: text("origin")?,
                key: text("key_position")?.parse().unwrap_or_default(),
                parent: text("parent")?,
                choices: text("choices")?,
            })
        })
        .collect()
}
