use sqlx::error::BoxDynError;

use crate::driver::{DefaultDriver, Dialect, Driver};

/// A row that belongs to a table. Normally derived.
pub trait Entity: Send + Sync + Unpin + 'static {
    /// The type of the column with `#[id]`.
    type Id: Send + Sync;

    /// The name of the table.
    const TABLE: &'static str;
    /// The columns that a client may sort and filter on: fields with
    /// `#[search]`.
    const SEARCH: &'static [SearchColumn] = &[];
    /// Every field, for programs that show or change any entity. The derive
    /// macro writes it, and an entity by hand can leave it out.
    const FIELDS: &'static [EntityField] = &[];

    /// The value of the column with `#[id]`.
    fn id(&self) -> &Self::Id;

    /// Checks a value that a client wrote for the column with this index.
    #[doc(hidden)]
    fn check_search(_column: usize, _value: &str) -> Result<(), crate::search::WrongValue> {
        Err(crate::search::WrongValue)
    }
}

/// A field of an entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EntityField {
    /// The name in JSON.
    pub name: &'static str,
    /// Who gives it a value.
    pub role: FieldRole,
    /// The table that it points at, from `#[belongs_to(...)]`.
    pub parent: Option<&'static str>,
}

/// Who gives a field its value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum FieldRole {
    /// The database: `#[id]`.
    Id,
    /// The application, once: `#[id(assigned)]`.
    AssignedId,
    /// Counts the changes: `#[version]`.
    Version,
    /// `#[created_at]`
    Created,
    /// `#[updated_at]`
    Updated,
    /// The work that saves the row: `#[tenant]`.
    Tenant,
    /// Whoever saves the row.
    Value,
}

/// A column that a client may sort and filter on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchColumn {
    /// The name in JSON and in the address.
    pub name: &'static str,
    /// The name in the database.
    pub column: &'static str,
}

/// How an entity is saved in one kind of database. The derive macro writes it
/// for each database that has the types of the fields.
#[doc(hidden)]
pub trait Stored<D: Driver = DefaultDriver>: Entity + FromQuery<D> {
    const STATEMENTS: [Statements; 3];

    fn bind_id(id: &Self::Id, arguments: &mut D::Arguments) -> Result<(), BoxDynError>;
    fn bind_insert(&self, arguments: &mut D::Arguments) -> Result<(), BoxDynError>;
    /// All values followed by the id and, when there is one, the version.
    fn bind_update(&self, arguments: &mut D::Arguments) -> Result<(), BoxDynError>;
    /// Reads a value that a client wrote as the type of the column.
    fn bind_search(
        column: usize,
        value: &str,
        arguments: &mut D::Arguments,
    ) -> Result<(), BoxDynError>;

    /// The tenant of the running work, for an entity with `#[tenant]`.
    fn bind_tenant(_arguments: &mut D::Arguments) -> Result<(), BoxDynError> {
        Ok(())
    }

    fn statements() -> &'static Statements {
        let [postgres, mysql, sqlite] = Self::STATEMENTS_REF;
        match D::DIALECT {
            Dialect::Postgres => postgres,
            Dialect::MySql => mysql,
            Dialect::Sqlite => sqlite,
        }
    }

    const STATEMENTS_REF: &'static [Statements; 3] = &Self::STATEMENTS;
}

/// The SQL of the common operations in one dialect.
#[derive(Debug, Clone, Copy)]
pub struct Statements {
    /// `select <columns> from <table>`
    pub select: &'static str,
    /// The quoted column of the id.
    pub id: &'static str,
    /// Adds a row and returns it.
    pub insert: &'static str,
    /// Reads the row that was just inserted, in a database that cannot return
    /// it. Without it the application chose the id.
    pub inserted: Option<&'static str>,
    /// Finds a row by its id.
    pub find: &'static str,
    /// Changes a row.
    pub update: &'static str,
    /// Removes a row.
    pub delete: &'static str,
    /// Lists the rows by id.
    pub list: &'static str,
    /// Counts the rows.
    pub count: &'static str,
    /// The update only applies to the version that was read.
    pub versioned: bool,
    /// The quoted column with `#[tenant]`. The other statements compare it with
    /// one more parameter: the first one of `list`, and otherwise the last.
    pub tenant: Option<&'static str>,
}

/// An entity that points at another, from a field with `#[belongs_to(...)]`.
pub trait BelongsTo<P: Entity>: Entity {
    /// The column with the id of the parent.
    const COLUMN: &'static str;

    /// The id of the row that this one belongs to.
    fn parent_id(&self) -> &P::Id;
}

/// A type that can be read from a row: an entity, `#[derive(Row)]`, or a single
/// value in the first column.
pub trait FromQuery<D: Driver = DefaultDriver>: Sized {
    /// The columns that must be in the answer. `None` for a single value.
    #[doc(hidden)]
    const COLUMNS: Option<&'static [&'static str]> = None;
    /// Whether the rows belong to tenants, by a column with `#[tenant]`.
    #[doc(hidden)]
    const TENANT: bool = false;

    /// Reads the value from a row.
    fn from_query(row: &D::Row) -> Result<Self, sqlx::Error>;
}

macro_rules! scalar {
    ($($type:ty),*) => {$(
        impl<D: Driver> FromQuery<D> for $type
        where
            $type: sqlx::Type<D> + for<'r> sqlx::Decode<'r, D>,
        {
            fn from_query(row: &D::Row) -> Result<Self, sqlx::Error> {
                D::first(row)
            }
        }
        impl<D: Driver> FromQuery<D> for Option<$type>
        where
            Option<$type>: sqlx::Type<D> + for<'r> sqlx::Decode<'r, D>,
        {
            fn from_query(row: &D::Row) -> Result<Self, sqlx::Error> {
                D::first(row)
            }
        }
    )*};
}
scalar!(
    bool,
    i16,
    i32,
    i64,
    f32,
    f64,
    String,
    Vec<u8>,
    crate::Vector
);
#[cfg(feature = "uuid")]
scalar!(sqlx::types::Uuid);
#[cfg(feature = "chrono")]
scalar!(
    sqlx::types::chrono::DateTime<sqlx::types::chrono::Utc>,
    sqlx::types::chrono::NaiveDate,
    sqlx::types::chrono::NaiveDateTime,
    sqlx::types::chrono::NaiveTime
);
#[cfg(feature = "decimal")]
scalar!(sqlx::types::Decimal);

/// Stops the build when a query does not return a column that its type reads.
#[doc(hidden)]
#[allow(clippy::missing_panics_doc)]
pub const fn require_columns(wanted: Option<&'static [&'static str]>, found: &[&str]) {
    let Some(column) = missing_column(wanted, found) else {
        return;
    };
    // Text cannot be put together in the usual way while compiling.
    let mut message = [b' '; 220];
    let mut length = 0;
    let parts = [
        "the query does not return the column `",
        column,
        "`, which its type reads; name it with `as`\n  help: `scafra explain SCF0305` tells more",
    ];
    let mut part = 0;
    while part < parts.len() {
        let bytes = parts[part].as_bytes();
        let mut index = 0;
        while index < bytes.len() && length < message.len() {
            message[length] = bytes[index];
            length += 1;
            index += 1;
        }
        part += 1;
    }
    match std::str::from_utf8(message.split_at(length).0) {
        Ok(message) => panic!("{}", message),
        Err(_) => panic!("the query does not return a column that its type reads"),
    }
}

/// The first column in `wanted` that is not in `found`.
const fn missing_column(
    wanted: Option<&'static [&'static str]>,
    found: &[&str],
) -> Option<&'static str> {
    let Some(wanted) = wanted else {
        return None;
    };
    let mut index = 0;
    while index < wanted.len() {
        let mut other = 0;
        let mut exists = false;
        while other < found.len() {
            if same(wanted[index].as_bytes(), found[other].as_bytes()) {
                exists = true;
            }
            other += 1;
        }
        if !exists {
            return Some(wanted[index]);
        }
        index += 1;
    }
    None
}

const fn same(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut index = 0;
    while index < left.len() {
        if !left[index].eq_ignore_ascii_case(&right[index]) {
            return false;
        }
        index += 1;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_column_that_a_query_forgets_is_named() {
        let wanted = Some(&["id", "Name"] as &[_]);
        require_columns(wanted, &["name", "ID", "more"]);
        require_columns(None, &[]);
        let panic = std::panic::catch_unwind(|| require_columns(wanted, &["id", "nam"]));
        let panic = panic.expect_err("a column is missing");
        let message = panic.downcast_ref::<String>().expect("a text");
        assert!(
            message.contains("does not return the column `Name`"),
            "{message}"
        );
    }
}
