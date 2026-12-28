//! What differs between the databases.
//!
//! Everything above this file is written once. SQLx is generic over databases
//! too, but its bounds on borrowed connections do not carry through generic
//! code, so each driver runs statements here with its own concrete types.

use std::{future::Future, pin::Pin};

use sqlx::{
    migrate::Migrator, pool::PoolConnection, Arguments, Database, Decode, Encode, Pool, SqlStr,
    Transaction, Type,
};

use crate::{
    transaction::{Access, TransactionOptions},
    PoolOptions,
};

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// The kind of SQL that a database understands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    /// PostgreSQL.
    Postgres,
    /// MySQL and MariaDB.
    MySql,
    /// SQLite.
    Sqlite,
}

impl Dialect {
    /// The name in the OpenTelemetry semantic conventions.
    pub(crate) const fn system(self) -> &'static str {
        match self {
            Self::Postgres => "postgresql",
            Self::MySql => "mysql",
            Self::Sqlite => "sqlite",
        }
    }

    /// `$1` or `?`.
    pub(crate) fn parameter(self, position: usize) -> String {
        match self {
            Self::MySql => "?".to_owned(),
            Self::Postgres | Self::Sqlite => format!("${position}"),
        }
    }

    pub(crate) fn quote(self, name: &str) -> String {
        match self {
            Self::MySql => format!("`{name}`"),
            Self::Postgres | Self::Sqlite => format!("\"{name}\""),
        }
    }
}

/// A database that Scafra can use: [`Postgres`](sqlx::Postgres),
/// [`MySql`](sqlx::MySql) or [`Sqlite`](sqlx::Sqlite).
///
/// The methods are for the generated repositories.
pub trait Driver: Database + sealed::Sealed {
    /// The SQL that this database speaks.
    const DIALECT: Dialect;
    /// How an address starts, for messages.
    #[doc(hidden)]
    const EXAMPLE: &'static str;
    /// Answers with the number of tables that keep track of migrations.
    #[doc(hidden)]
    const FIND_MIGRATIONS: &'static str;

    /// The columns of all tables in the schema of the connection.
    #[doc(hidden)]
    const COLUMNS: &'static str;

    /// Sets the schema that a connection looks in first.
    #[doc(hidden)]
    fn use_schema<'a>(
        _connection: &'a mut Self::Connection,
        _schema: &'a str,
    ) -> BoxFuture<'a, Result<(), sqlx::Error>> {
        Box::pin(std::future::ready(Ok(())))
    }

    /// One connection to the same database for work in one schema, which is
    /// made when it is missing.
    #[doc(hidden)]
    fn pool_in_schema<'a>(
        pool: &'a Pool<Self>,
        _schema: &'a str,
    ) -> BoxFuture<'a, Result<Pool<Self>, sqlx::Error>> {
        Box::pin(std::future::ready(Ok(pool.clone())))
    }

    #[doc(hidden)]
    fn connect<'a>(
        url: &'a str,
        options: &'a PoolOptions,
    ) -> BoxFuture<'a, Result<Pool<Self>, sqlx::Error>>;

    #[doc(hidden)]
    fn fetch_all<'a>(
        connection: &'a mut Self::Connection,
        sql: SqlStr,
        arguments: Self::Arguments,
    ) -> BoxFuture<'a, Result<Vec<Self::Row>, sqlx::Error>>;

    #[doc(hidden)]
    fn fetch_optional<'a>(
        connection: &'a mut Self::Connection,
        sql: SqlStr,
        arguments: Self::Arguments,
    ) -> BoxFuture<'a, Result<Option<Self::Row>, sqlx::Error>>;

    /// The number of rows that were changed or, on MySQL, matched.
    #[doc(hidden)]
    fn execute<'a>(
        connection: &'a mut Self::Connection,
        sql: SqlStr,
        arguments: Self::Arguments,
    ) -> BoxFuture<'a, Result<u64, sqlx::Error>>;

    /// Runs statements without arguments.
    #[doc(hidden)]
    fn batch<'a>(
        connection: &'a mut Self::Connection,
        sql: SqlStr,
    ) -> BoxFuture<'a, Result<(), sqlx::Error>>;

    #[doc(hidden)]
    fn begin(
        connection: PoolConnection<Self>,
        options: TransactionOptions,
    ) -> BoxFuture<'static, Result<Transaction<'static, Self>, sqlx::Error>>;

    #[doc(hidden)]
    fn migrate<'a>(
        pool: &'a Pool<Self>,
        migrator: &'a Migrator,
    ) -> BoxFuture<'a, Result<(), sqlx::migrate::MigrateError>>;

    /// The databases on the server.
    #[doc(hidden)]
    fn database_names(pool: &Pool<Self>) -> BoxFuture<'_, Result<Vec<String>, sqlx::Error>>;

    /// Deletes everything in the database.
    #[doc(hidden)]
    fn clear(connection: &mut Self::Connection) -> BoxFuture<'_, Result<(), sqlx::Error>>;

    #[doc(hidden)]
    fn bind<'a, T>(
        arguments: &mut Self::Arguments,
        value: T,
    ) -> Result<(), sqlx::error::BoxDynError>
    where
        T: Encode<'a, Self> + Type<Self>,
    {
        arguments.add(value)
    }

    #[doc(hidden)]
    fn bind_value(
        arguments: &mut Self::Arguments,
        value: crate::Value,
    ) -> Result<(), sqlx::error::BoxDynError>;

    #[doc(hidden)]
    fn read_integer(row: &Self::Row, name: &str) -> Result<Option<i64>, sqlx::Error>;

    #[doc(hidden)]
    fn read_text(row: &Self::Row, name: &str) -> Result<Option<String>, sqlx::Error>;

    #[doc(hidden)]
    fn read_bytes(row: &Self::Row, name: &str) -> Result<Option<Vec<u8>>, sqlx::Error>;

    #[doc(hidden)]
    fn column<'a, T>(row: &'a Self::Row, name: &str) -> Result<T, sqlx::Error>
    where
        T: Decode<'a, Self> + Type<Self>;

    #[doc(hidden)]
    fn first<'a, T>(row: &'a Self::Row) -> Result<T, sqlx::Error>
    where
        T: Decode<'a, Self> + Type<Self>;
}

mod sealed {
    pub trait Sealed {}
    #[cfg(feature = "postgres")]
    impl Sealed for sqlx::Postgres {}
    #[cfg(feature = "mysql")]
    impl Sealed for sqlx::MySql {}
    #[cfg(feature = "sqlite")]
    impl Sealed for sqlx::Sqlite {}
}

/// The methods that only differ in their types.
macro_rules! statements {
    () => {
        fn fetch_all<'a>(
            connection: &'a mut Self::Connection,
            sql: SqlStr,
            arguments: Self::Arguments,
        ) -> BoxFuture<'a, Result<Vec<Self::Row>, sqlx::Error>> {
            Box::pin(async move {
                sqlx::query_with::<Self, _>(sql, arguments)
                    .fetch_all(connection)
                    .await
            })
        }

        fn fetch_optional<'a>(
            connection: &'a mut Self::Connection,
            sql: SqlStr,
            arguments: Self::Arguments,
        ) -> BoxFuture<'a, Result<Option<Self::Row>, sqlx::Error>> {
            Box::pin(async move {
                sqlx::query_with::<Self, _>(sql, arguments)
                    .fetch_optional(connection)
                    .await
            })
        }

        fn execute<'a>(
            connection: &'a mut Self::Connection,
            sql: SqlStr,
            arguments: Self::Arguments,
        ) -> BoxFuture<'a, Result<u64, sqlx::Error>> {
            Box::pin(async move {
                sqlx::query_with::<Self, _>(sql, arguments)
                    .execute(connection)
                    .await
                    .map(|result| result.rows_affected())
            })
        }

        fn batch<'a>(
            connection: &'a mut Self::Connection,
            sql: SqlStr,
        ) -> BoxFuture<'a, Result<(), sqlx::Error>> {
            Box::pin(async move { sqlx::raw_sql(sql).execute(connection).await.map(|_| ()) })
        }

        fn bind_value(
            arguments: &mut Self::Arguments,
            value: crate::Value,
        ) -> Result<(), sqlx::error::BoxDynError> {
            match value {
                crate::Value::Integer(value) => arguments.add(value),
                crate::Value::Text(value) => arguments.add(value),
                crate::Value::Bytes(value) => arguments.add(value),
            }
        }

        fn read_integer(row: &Self::Row, name: &str) -> Result<Option<i64>, sqlx::Error> {
            sqlx::Row::try_get(row, name)
        }

        fn read_text(row: &Self::Row, name: &str) -> Result<Option<String>, sqlx::Error> {
            sqlx::Row::try_get(row, name)
        }

        fn read_bytes(row: &Self::Row, name: &str) -> Result<Option<Vec<u8>>, sqlx::Error> {
            sqlx::Row::try_get(row, name)
        }

        fn column<'a, T>(row: &'a Self::Row, name: &str) -> Result<T, sqlx::Error>
        where
            T: Decode<'a, Self> + Type<Self>,
        {
            sqlx::Row::try_get(row, name)
        }

        fn first<'a, T>(row: &'a Self::Row) -> Result<T, sqlx::Error>
        where
            T: Decode<'a, Self> + Type<Self>,
        {
            sqlx::Row::try_get(row, 0)
        }
    };
}

/// These databases have a lock that lets one instance work at a time.
#[cfg(any(feature = "postgres", feature = "mysql"))]
macro_rules! migrate {
    () => {
        fn migrate<'a>(
            pool: &'a Pool<Self>,
            migrator: &'a Migrator,
        ) -> BoxFuture<'a, Result<(), sqlx::migrate::MigrateError>> {
            Box::pin(migrator.run(pool))
        }
    };
}

/// The parser can repeat the address, which holds a password, so its own error
/// is left out.
fn address<D: Driver, T: std::str::FromStr>(url: &str) -> Result<T, sqlx::Error> {
    if let Some(message) = foreign_scheme(D::DIALECT, D::EXAMPLE, url) {
        return Err(sqlx::Error::Configuration(message.into()));
    }
    url.parse().map_err(|_| {
        sqlx::Error::Configuration(
            format!("the address of the database must look like {}", D::EXAMPLE).into(),
        )
    })
}

/// The beginnings of the addresses of each database, as SQLx reads them, and
/// the feature of scafra-data that selects the database.
const SCHEMES: [(Dialect, &[&str], &str, &str); 3] = [
    (
        Dialect::Postgres,
        &["postgres", "postgresql"],
        "postgres",
        "PostgreSQL",
    ),
    (Dialect::MySql, &["mysql", "mariadb"], "mysql", "MySQL"),
    (Dialect::Sqlite, &["sqlite"], "sqlite", "SQLite"),
];

/// Why an address is for another database than this program uses, such as
/// `postgres://…` for a program that is built for SQLite. SQLite would read it
/// as the name of a file and say only that it cannot open it. Only the scheme
/// of the address is repeated, never the rest, which can hold a password.
fn foreign_scheme(dialect: Dialect, example: &str, url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once(':')?;
    let scheme = scheme.to_ascii_lowercase();
    let (_, expected, feature, name) = SCHEMES
        .iter()
        .find(|(candidate, ..)| *candidate == dialect)?;
    if expected.contains(&scheme.as_str()) {
        return None;
    }
    let other = SCHEMES
        .iter()
        .find(|(_, schemes, ..)| schemes.contains(&scheme.as_str()));
    // Without a known scheme or `//`, a drive letter for SQLite, such as in
    // `C:/data/app.db`, is no address of another database.
    let is_address = scheme
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.'))
        && rest.starts_with("//");
    if other.is_none() && !is_address {
        return None;
    }
    let advice = other
        .map(|(_, _, other_feature, other_name)| {
            format!("; to use {other_name}, enable the feature `{other_feature}` of scafra-data")
        })
        .unwrap_or_default();
    Some(format!(
        "the address of the database starts with `{scheme}:`, but this program is built for {name} (the feature `{feature}` of scafra-data), whose addresses look like {example}{advice}"
    ))
}

fn pool<D: Database>(options: &PoolOptions) -> sqlx::pool::PoolOptions<D> {
    sqlx::pool::PoolOptions::new()
        .max_connections(options.max_connections)
        .min_connections(options.min_connections)
        .acquire_timeout(options.acquire_timeout)
        .idle_timeout(options.idle_timeout)
        .max_lifetime(options.max_lifetime)
}

/// `isolation level serializable`, for the databases with standard SQL.
#[cfg(any(feature = "postgres", feature = "mysql"))]
fn isolation(level: crate::Isolation) -> &'static str {
    use crate::Isolation;
    match level {
        Isolation::ReadCommitted => "isolation level read committed",
        Isolation::RepeatableRead => "isolation level repeatable read",
        Isolation::Serializable => "isolation level serializable",
    }
}

#[cfg(feature = "postgres")]
impl Driver for sqlx::Postgres {
    const DIALECT: Dialect = Dialect::Postgres;
    const COLUMNS: &'static str = include_str!("columns/postgres.sql");
    const EXAMPLE: &'static str = "postgres://user:password@host/database";
    const FIND_MIGRATIONS: &'static str =
        "select count(*) from pg_catalog.pg_class where oid = to_regclass('_sqlx_migrations')";

    statements!();
    migrate!();

    fn use_schema<'a>(
        connection: &'a mut Self::Connection,
        schema: &'a str,
    ) -> BoxFuture<'a, Result<(), sqlx::Error>> {
        let schema = schema.replace('"', "");
        Self::batch(
            connection,
            trusted(format!("set search_path to \"{schema}\", public")),
        )
    }

    fn pool_in_schema<'a>(
        pool: &'a Pool<Self>,
        schema: &'a str,
    ) -> BoxFuture<'a, Result<Pool<Self>, sqlx::Error>> {
        Box::pin(async move {
            let quoted = format!("\"{}\"", schema.replace('"', ""));
            let mut connection = pool.acquire().await?;
            let make = format!("create schema if not exists {quoted}");
            Self::batch(&mut connection, trusted(make)).await?;
            let options = (*pool.connect_options()).clone();
            let options = options.options([("search_path", format!("{quoted},public"))]);
            sqlx::pool::PoolOptions::new()
                .max_connections(2)
                .connect_with(options)
                .await
        })
    }

    fn connect<'a>(
        url: &'a str,
        options: &'a PoolOptions,
    ) -> BoxFuture<'a, Result<Pool<Self>, sqlx::Error>> {
        Box::pin(async move {
            let mut connect = address::<Self, sqlx::postgres::PgConnectOptions>(url)?;
            if let Some(name) = &options.application_name {
                connect = connect.application_name(name);
            }
            let pool = if options.schemas {
                // A tenant never gets the connection of another one as it was.
                pool(options).after_release(|connection, _| {
                    Box::pin(async move {
                        Self::batch(connection, trusted("reset search_path".to_owned())).await?;
                        Ok(true)
                    })
                })
            } else {
                pool(options)
            };
            pool.connect_with(connect).await
        })
    }

    fn database_names(pool: &Pool<Self>) -> BoxFuture<'_, Result<Vec<String>, sqlx::Error>> {
        Box::pin(sqlx::query_scalar("select datname::text from pg_database").fetch_all(pool))
    }

    fn clear(connection: &mut Self::Connection) -> BoxFuture<'_, Result<(), sqlx::Error>> {
        Self::batch(
            connection,
            trusted(
                "do $$ declare name text := current_schema(); begin \
                 execute format('drop schema %I cascade', name); \
                 execute format('create schema %I', name); end $$"
                    .to_owned(),
            ),
        )
    }

    fn begin(
        connection: PoolConnection<Self>,
        options: TransactionOptions,
    ) -> BoxFuture<'static, Result<Transaction<'static, Self>, sqlx::Error>> {
        Box::pin(async move {
            let mut statement = String::from("begin");
            if let Some(level) = options.isolation {
                statement.push(' ');
                statement.push_str(isolation(level));
            }
            if options.access == Access::ReadOnly {
                statement.push_str(" read only");
            }
            let mut transaction = Transaction::begin(connection, Some(trusted(statement))).await?;
            if let Some(limit) = options.timeout {
                // The database then also stops a statement that is running,
                // which would otherwise delay the rollback.
                let milliseconds = limit.as_millis().clamp(1, i32::MAX as u128);
                Self::batch(
                    &mut transaction,
                    trusted(format!("set local statement_timeout = {milliseconds}")),
                )
                .await?;
            }
            Ok(transaction)
        })
    }
}

#[cfg(feature = "mysql")]
impl Driver for sqlx::MySql {
    const DIALECT: Dialect = Dialect::MySql;
    const COLUMNS: &'static str = include_str!("columns/mysql.sql");
    const EXAMPLE: &'static str = "mysql://user:password@host/database";
    const FIND_MIGRATIONS: &'static str = "select count(*) from information_schema.tables \
         where table_schema = database() and table_name = '_sqlx_migrations'";

    statements!();
    migrate!();

    fn connect<'a>(
        url: &'a str,
        options: &'a PoolOptions,
    ) -> BoxFuture<'a, Result<Pool<Self>, sqlx::Error>> {
        Box::pin(async move {
            let connect = address::<Self, sqlx::mysql::MySqlConnectOptions>(url)?;
            pool(options).connect_with(connect).await
        })
    }

    fn database_names(pool: &Pool<Self>) -> BoxFuture<'_, Result<Vec<String>, sqlx::Error>> {
        Box::pin(
            sqlx::query_scalar("select cast(schema_name as char) from information_schema.schemata")
                .fetch_all(pool),
        )
    }

    fn clear(connection: &mut Self::Connection) -> BoxFuture<'_, Result<(), sqlx::Error>> {
        let list = "select cast(concat(if(table_type = 'VIEW', 'drop view `', 'drop table `'), \
             table_name, '`') as char) from information_schema.tables \
             where table_schema = database()";
        clear::<Self>(
            connection,
            list,
            ["set foreign_key_checks = 0", "set foreign_key_checks = 1"],
        )
    }

    fn begin(
        mut connection: PoolConnection<Self>,
        options: TransactionOptions,
    ) -> BoxFuture<'static, Result<Transaction<'static, Self>, sqlx::Error>> {
        Box::pin(async move {
            if let Some(level) = options.isolation {
                // Applies to the next transaction only.
                let statement = format!("set transaction {}", isolation(level));
                Self::batch(&mut connection, trusted(statement)).await?;
            }
            let statement = match options.access {
                Access::ReadWrite => "start transaction",
                Access::ReadOnly => "start transaction read only",
            };
            Transaction::begin(connection, Some(trusted(statement.to_owned()))).await
        })
    }
}

#[cfg(feature = "sqlite")]
impl Driver for sqlx::Sqlite {
    const DIALECT: Dialect = Dialect::Sqlite;
    const COLUMNS: &'static str = include_str!("columns/sqlite.sql");
    const EXAMPLE: &'static str = "sqlite://data/app.db or sqlite::memory:";
    const FIND_MIGRATIONS: &'static str =
        "select count(*) from sqlite_master where type = 'table' and name = '_sqlx_migrations'";

    statements!();

    /// SQLx has no lock for SQLite. The lock is on a file of its own, because
    /// closing the database file would release the locks of SQLite.
    fn migrate<'a>(
        pool: &'a Pool<Self>,
        migrator: &'a Migrator,
    ) -> BoxFuture<'a, Result<(), sqlx::migrate::MigrateError>> {
        Box::pin(async move {
            let mut path = pool.connect_options().get_filename().as_os_str().to_owned();
            // A database in memory has no other instances.
            let in_memory = path.as_encoded_bytes().starts_with(b"file:");
            path.push("-migrate");
            let lock = tokio::task::spawn_blocking(move || {
                if in_memory {
                    return None;
                }
                let file = std::fs::File::create(path).ok()?;
                file.lock().ok()?;
                Some(file)
            })
            .await;
            let result = migrator.run(pool).await;
            drop(lock);
            result
        })
    }

    fn connect<'a>(
        url: &'a str,
        options: &'a PoolOptions,
    ) -> BoxFuture<'a, Result<Pool<Self>, sqlx::Error>> {
        Box::pin(async move {
            let memory = url.contains(":memory:") || url.contains("mode=memory");
            let mut connect = address::<Self, sqlx::sqlite::SqliteConnectOptions>(url)?
                .create_if_missing(true)
                .foreign_keys(true)
                .busy_timeout(options.acquire_timeout);
            let mut pool = pool::<Self>(options);
            if memory {
                // Each connection has its own database in memory, and it is
                // gone when the connection closes.
                pool = pool
                    .max_connections(1)
                    .min_connections(1)
                    .idle_timeout(None)
                    .max_lifetime(None);
            } else {
                // Readers do not wait for the writer.
                connect = connect.journal_mode(sqlx::sqlite::SqliteJournalMode::Wal);
            }
            // A read-only transaction that was cancelled leaves its setting.
            pool.after_release(|connection, _| {
                Box::pin(async move {
                    Self::batch(connection, trusted("pragma query_only = 0".to_owned())).await?;
                    Ok(true)
                })
            })
            .connect_with(connect)
            .await
        })
    }

    fn database_names(pool: &Pool<Self>) -> BoxFuture<'_, Result<Vec<String>, sqlx::Error>> {
        Box::pin(sqlx::query_scalar("select name from pragma_database_list").fetch_all(pool))
    }

    fn clear(connection: &mut Self::Connection) -> BoxFuture<'_, Result<(), sqlx::Error>> {
        let list = "select 'drop ' || type || ' \"' || replace(name, '\"', '\"\"') || '\"' \
             from sqlite_master where type in ('table', 'view') and name not like 'sqlite\\_%' escape '\\'";
        clear::<Self>(
            connection,
            list,
            ["pragma foreign_keys = 0", "pragma foreign_keys = 1"],
        )
    }

    /// Transactions in SQLite are always serializable.
    fn begin(
        mut connection: PoolConnection<Self>,
        options: TransactionOptions,
    ) -> BoxFuture<'static, Result<Transaction<'static, Self>, sqlx::Error>> {
        Box::pin(async move {
            let statement = match options.access {
                // Taking the lock at once means that two writers wait for each
                // other here, instead of failing at their first change.
                Access::ReadWrite => "begin immediate",
                Access::ReadOnly => {
                    let sql = trusted("pragma query_only = 1".to_owned());
                    Self::batch(&mut connection, sql).await?;
                    "begin"
                }
            };
            Transaction::begin(connection, Some(trusted(statement.to_owned()))).await
        })
    }
}

/// Runs the statements that `list` answers with, between two others.
#[cfg(any(feature = "mysql", feature = "sqlite"))]
fn clear<'a, D: Driver>(
    connection: &'a mut D::Connection,
    list: &'static str,
    [before, after]: [&'static str; 2],
) -> BoxFuture<'a, Result<(), sqlx::Error>>
where
    String: Type<D> + for<'r> Decode<'r, D>,
{
    Box::pin(async move {
        let rows = D::fetch_all(
            connection,
            trusted(list.to_owned()),
            D::Arguments::default(),
        )
        .await?;
        D::batch(connection, trusted(before.to_owned())).await?;
        let mut result = Ok(());
        for row in rows {
            let statement = D::first::<String>(&row)?;
            result = D::batch(connection, trusted(statement)).await;
            if result.is_err() {
                break;
            }
        }
        D::batch(connection, trusted(after.to_owned())).await?;
        result
    })
}

/// SQL that is written by Scafra and holds no values from outside.
#[doc(hidden)]
pub fn trusted(sql: String) -> SqlStr {
    sqlx::SqlSafeStr::into_sql_str(sqlx::AssertSqlSafe(sql))
}

/// The database of the application: the one whose feature is on.
#[cfg(feature = "postgres")]
pub type DefaultDriver = sqlx::Postgres;
/// The database of the application: the one whose feature is on.
#[cfg(all(feature = "mysql", not(feature = "postgres")))]
pub type DefaultDriver = sqlx::MySql;
/// The database of the application: the one whose feature is on.
#[cfg(all(feature = "sqlite", not(any(feature = "postgres", feature = "mysql"))))]
pub type DefaultDriver = sqlx::Sqlite;
#[cfg(not(any(feature = "postgres", feature = "mysql", feature = "sqlite")))]
compile_error!("select a database for `scafra-data`: `postgres`, `mysql` or `sqlite`");

#[cfg(test)]
mod tests {
    use super::{foreign_scheme, Dialect};

    const SQLITE: &str = "sqlite://data/app.db or sqlite::memory:";

    #[test]
    fn an_address_for_another_database_is_named_without_its_password() {
        let message = foreign_scheme(Dialect::Sqlite, SQLITE, "postgres://shop:s3cret@db/shop")
            .expect("postgres in a SQLite program");
        assert!(message.contains("`postgres:`"), "{message}");
        assert!(message.contains("built for SQLite"), "{message}");
        assert!(message.contains("feature `postgres`"), "{message}");
        assert!(!message.contains("s3cret"), "{message}");

        let message = foreign_scheme(Dialect::Postgres, "postgres://…", "sqlite://data/app.db")
            .expect("sqlite in a PostgreSQL program");
        assert!(message.contains("built for PostgreSQL"), "{message}");
        assert!(foreign_scheme(Dialect::MySql, "mysql://…", "redis://cache").is_some());
    }

    #[test]
    fn addresses_of_the_database_itself_are_accepted() {
        for url in [
            "sqlite://data/app.db",
            "sqlite::memory:",
            "sqlite:app.db",
            "data/app.db",
            ":memory:",
            "C:/data/app.db",
        ] {
            assert_eq!(foreign_scheme(Dialect::Sqlite, SQLITE, url), None, "{url}");
        }
        for url in ["postgres://localhost/shop", "postgresql://localhost/shop"] {
            assert_eq!(foreign_scheme(Dialect::Postgres, "", url), None, "{url}");
        }
        for url in ["mysql://localhost/shop", "mariadb://localhost/shop"] {
            assert_eq!(foreign_scheme(Dialect::MySql, "", url), None, "{url}");
        }
    }

    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn sqlite_refuses_a_postgres_address_before_it_opens_a_file() {
        use super::Driver;
        let error = <sqlx::Sqlite as Driver>::connect(
            "postgres://shop:s3cret@db/shop",
            &crate::PoolOptions::default(),
        )
        .await
        .expect_err("a PostgreSQL address");
        let rendered = error.to_string();
        assert!(rendered.contains("built for SQLite"), "{rendered}");
        assert!(!rendered.contains("unable to open"), "{rendered}");
    }
}
