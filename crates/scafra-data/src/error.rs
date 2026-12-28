use std::sync::atomic::{AtomicBool, Ordering};

use scafra_foundation::ProblemDetails;

/// Why a database operation failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum DataError {
    /// There is no such row. A route answers 404.
    #[error("no matching row")]
    NotFound,

    /// A unique value already exists. Holds the name of the constraint.
    #[error("a row with the same unique value already exists")]
    Conflict {
        /// The rule in the database.
        constraint: Option<String>,
    },

    /// A row points at something that does not exist, or is still in use.
    #[error("a reference between rows is not valid")]
    InvalidReference {
        /// The rule in the database.
        constraint: Option<String>,
    },

    /// A `check` or `not null` rule in the database rejected the row.
    #[error("the database rejected a value")]
    InvalidValue {
        /// The rule in the database.
        constraint: Option<String>,
    },

    /// No connection could be made in time.
    #[error("the database is not available")]
    Unavailable(#[source] sqlx::Error),

    /// An inner call failed, so nothing in the transaction was saved.
    #[error("the transaction was rolled back because an inner operation failed")]
    RolledBack,

    /// Somebody else changed the row after it was read.
    #[error("the row was changed by somebody else")]
    Stale,

    /// The transaction reached the time limit and was rolled back.
    #[error("the transaction took too long and was rolled back")]
    TimedOut,

    /// A part asked for a stronger isolation than the transaction it is in.
    #[error("the running transaction has a weaker isolation than this part needs")]
    WeakerIsolation,

    /// Something else that was part of the transaction failed.
    #[error("{0}")]
    Other(#[source] Box<dyn std::error::Error + Send + Sync>),

    /// Rows that belong to a tenant were asked for outside its work.
    #[error("the data belongs to a tenant, and the work has none")]
    NoTenant,

    /// This database cannot do it.
    #[error("{0}")]
    Unsupported(&'static str),

    /// One transaction cannot cover two databases.
    #[error("a transaction can only use one database")]
    SeveralDatabases,

    /// The tables are not as the program expects.
    #[error("the database schema is not up to date: {0}")]
    Schema(String),

    /// A migration failed.
    #[error("a migration failed: {0}")]
    Migration(#[source] sqlx::migrate::MigrateError),

    /// The database refused a statement, or does not answer.
    #[error("a database operation failed: {0}")]
    Database(#[source] sqlx::Error),
}

impl From<sqlx::Error> for DataError {
    fn from(error: sqlx::Error) -> Self {
        match &error {
            sqlx::Error::RowNotFound => Self::NotFound,
            sqlx::Error::PoolTimedOut | sqlx::Error::PoolClosed | sqlx::Error::Io(_) => {
                Self::Unavailable(error)
            }
            sqlx::Error::Database(database) => {
                use sqlx::error::ErrorKind;
                let constraint = database.constraint().map(str::to_owned);
                if is_sqlite_restrict(database.as_ref()) {
                    return Self::InvalidReference { constraint };
                }
                match database.kind() {
                    ErrorKind::UniqueViolation => Self::Conflict { constraint },
                    ErrorKind::ForeignKeyViolation => Self::InvalidReference { constraint },
                    ErrorKind::NotNullViolation
                    | ErrorKind::CheckViolation
                    | ErrorKind::ExclusionViolation => Self::InvalidValue { constraint },
                    _ => Self::Database(error),
                }
            }
            _ => Self::Database(error),
        }
    }
}

/// SQLite carries out `on delete restrict` and `on update restrict` as a
/// trigger, so the error has the code of a trigger, 1811, not the 787 of a
/// foreign key. Only the text, which SQLite sets itself, tells it apart from
/// a `raise` in a trigger of the application; that one stays a database error.
#[cfg(feature = "sqlite")]
fn is_sqlite_restrict(database: &dyn sqlx::error::DatabaseError) -> bool {
    database
        .try_downcast_ref::<sqlx::sqlite::SqliteError>()
        .is_some()
        && database.code().as_deref() == Some("1811")
        && database.message() == "FOREIGN KEY constraint failed"
}

#[cfg(not(feature = "sqlite"))]
fn is_sqlite_restrict(_: &dyn sqlx::error::DatabaseError) -> bool {
    false
}

impl DataError {
    /// `true` when the same transaction can succeed if it runs again: the
    /// database stopped it to keep others correct.
    pub fn is_retryable(&self) -> bool {
        let Self::Database(sqlx::Error::Database(database)) = self else {
            return false;
        };
        // PostgreSQL and MySQL: serialization failure and deadlock. SQLite:
        // busy and locked, also in their extended forms.
        matches!(
            database.code().as_deref(),
            Some("40001" | "40P01" | "5" | "6" | "261" | "517" | "262")
        )
    }

    /// The entry that `scafra explain` shows.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Unavailable(sqlx::Error::Configuration(_)) => "SCF0602",
            Self::Unavailable(_) => "SCF0603",
            Self::Schema(_) => "SCF0604",
            Self::Migration(_) => "SCF0605",
            Self::NoTenant => "SCF0308",
            _ => "SCF0600",
        }
    }

    /// What a client may know. Names of tables and constraints stay private.
    pub fn problem(&self) -> ProblemDetails {
        let (status, code, detail) = match self {
            Self::NotFound => (404, "not_found", "resource not found"),
            Self::Conflict { .. } => (409, "conflict", "the resource already exists"),
            Self::InvalidReference { .. } => (
                409,
                "invalid_reference",
                "the resource refers to something that does not exist or is in use",
            ),
            Self::InvalidValue { .. } => (422, "invalid_value", "a value is not allowed"),
            Self::Stale => (
                409,
                "stale_version",
                "the resource was changed by somebody else; read it again",
            ),
            Self::NoTenant => (403, "no_tenant", "the request does not belong to a tenant"),
            Self::TimedOut => (503, "timeout", "the service did not answer in time"),
            Self::Unavailable(_) => (503, "unavailable", "the service is not available"),
            _ => (500, "internal_error", "internal server error"),
        };
        ProblemDetails {
            detail: Some(detail.to_owned()),
            ..ProblemDetails::new(status, code)
        }
    }
}

#[cfg(feature = "web")]
impl From<DataError> for scafra_web::AppError {
    fn from(error: DataError) -> Self {
        let problem = error.problem();
        if problem.status >= 500 {
            log_failure(&error);
        }
        // The answer never has the text of the database.
        Self::Problem(problem.into())
    }
}

/// Whether the log of a failure has the text of the database. One value for
/// the process, as `data.log_error_detail` is: errors become answers where no
/// configuration is at hand. Until startup sets it, debug builds only.
static LOG_ERROR_DETAIL: AtomicBool = AtomicBool::new(cfg!(debug_assertions));

/// Applies `data.log_error_detail`. Called once at startup.
#[doc(hidden)]
pub fn log_error_detail(enabled: bool) {
    LOG_ERROR_DETAIL.store(enabled, Ordering::Relaxed);
}

/// Logs a failure that the client only sees as a 500 or 503.
///
/// The text of the database, such as `relation "x" does not exist`, can hold
/// values from a statement or a row. With `data.log_error_detail`, which is on
/// in debug builds unless set, it is in the same entry. Without it, it is only
/// at the level `debug`, and the entry at `error` has the code alone.
#[cfg(feature = "web")]
fn log_failure(error: &DataError) {
    let code = database_code(error);
    if LOG_ERROR_DETAIL.load(Ordering::Relaxed) {
        tracing::error!(
            error_kind = "database",
            code = code.as_deref(),
            reason = reason(error),
            detail = %error,
            "a database operation failed; see `scafra explain {}`",
            error.code()
        );
    } else {
        tracing::debug!(detail = %error, "database error detail");
        tracing::error!(
            error_kind = "database",
            code = code.as_deref(),
            reason = reason(error),
            "a database operation failed; see `scafra explain {}`",
            error.code()
        );
    }
}

/// So `?` also works where an error is anything that a route can answer, and a
/// route can return `Result<_, DataError>`.
#[cfg(feature = "web")]
impl scafra_web::axum::response::IntoResponse for DataError {
    fn into_response(self) -> scafra_web::axum::response::Response {
        scafra_web::AppError::from(self).into_response()
    }
}

/// What happened, in words that never have a value from a statement or a row.
#[cfg(feature = "web")]
fn reason(error: &DataError) -> &'static str {
    match error {
        DataError::Unavailable(sqlx::Error::PoolTimedOut) => {
            "no connection was free, or could be made, in time"
        }
        DataError::Unavailable(sqlx::Error::PoolClosed) => "the application is stopping",
        DataError::Unavailable(_) => "the connection to the database broke",
        DataError::TimedOut => "the transaction took too long",
        DataError::Schema(_) => "the tables are not as the application expects",
        DataError::Database(sqlx::Error::Database(_)) => "the database refused the statement",
        DataError::Database(_) => "the answer of the database could not be read",
        _ => "the work could not be done",
    }
}

/// The SQLSTATE, which never contains data from a row.
#[cfg(feature = "web")]
fn database_code(error: &DataError) -> Option<String> {
    match error {
        DataError::Database(sqlx::Error::Database(database)) => {
            database.code().map(|code| code.into_owned())
        }
        _ => None,
    }
}

impl From<scafra_foundation::resilience::Rejected> for DataError {
    fn from(rejected: scafra_foundation::resilience::Rejected) -> Self {
        Self::Other(rejected.into())
    }
}

#[cfg(all(test, feature = "web"))]
mod tests {
    use super::DataError;
    use std::sync::{Arc, Mutex};
    use tracing::{
        field::{Field, Visit},
        span, Event, Level, Metadata, Subscriber,
    };

    /// Keeps the fields of each event at the level `error`.
    #[derive(Clone, Default)]
    struct Recorder(Arc<Mutex<Vec<String>>>);

    impl Visit for Recorder {
        fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
            if let Ok(mut lines) = self.0.lock() {
                lines.push(format!("{}={value:?}", field.name()));
            }
        }
    }

    impl Subscriber for Recorder {
        fn enabled(&self, _: &Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _: &span::Attributes<'_>) -> span::Id {
            span::Id::from_u64(1)
        }
        fn record(&self, _: &span::Id, _: &span::Record<'_>) {}
        fn record_follows_from(&self, _: &span::Id, _: &span::Id) {}
        fn event(&self, event: &Event<'_>) {
            if *event.metadata().level() == Level::ERROR {
                event.record(&mut self.clone());
            }
        }
        fn enter(&self, _: &span::Id) {}
        fn exit(&self, _: &span::Id) {}
    }

    fn logged_and_answered(error: DataError) -> (String, String) {
        let recorder = Recorder::default();
        let answer = tracing::subscriber::with_default(recorder.clone(), || {
            scafra_web::AppError::from(error)
        });
        let logged = recorder
            .0
            .lock()
            .map(|lines| lines.join("\n"))
            .unwrap_or_default();
        let scafra_web::AppError::Problem(problem) = answer else {
            panic!("a database error is a problem");
        };
        (logged, format!("{problem:?}"))
    }

    /// The only test that changes the setting of the process.
    #[test]
    fn the_log_has_the_text_of_the_database_when_configured_but_the_answer_never() {
        let missing = || DataError::Schema(r#"relation "orders" does not exist"#.to_owned());
        // The default, before startup applies `data.log_error_detail`.
        let (logged, answered) = logged_and_answered(missing());
        assert!(logged.contains("SCF0604"), "{logged}");
        assert_eq!(
            logged.contains(r#"relation "orders" does not exist"#),
            cfg!(debug_assertions),
            "{logged}"
        );
        assert!(!answered.contains("orders"), "{answered}");

        for enabled in [true, false] {
            super::log_error_detail(enabled);
            let (logged, answered) = logged_and_answered(missing());
            assert_eq!(logged.contains("orders"), enabled, "{logged}");
            assert!(!answered.contains("orders"), "{answered}");
        }
        super::log_error_detail(cfg!(debug_assertions));
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod sqlite_tests {
    use super::DataError;

    /// A parent with a child whose reference is `on delete restrict`, and a
    /// trigger of the application that refuses a name.
    async fn database() -> sqlx::SqlitePool {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("an in-memory database opens");
        for statement in [
            "create table parent (id integer primary key, name text not null)",
            "create table child (id integer primary key, \
             parent_id integer not null references parent (id) on delete restrict)",
            "create trigger no_admin before insert on parent when new.name = 'admin' \
             begin select raise(abort, 'the name is reserved'); end",
            "insert into parent (id, name) values (1, 'a')",
            "insert into child (id, parent_id) values (1, 1)",
        ] {
            sqlx::query(statement)
                .execute(&pool)
                .await
                .expect("the schema is created");
        }
        pool
    }

    #[tokio::test]
    async fn deleting_a_row_that_a_restrict_reference_uses_is_an_invalid_reference() {
        let pool = database().await;
        let error = sqlx::query("delete from parent where id = 1")
            .execute(&pool)
            .await
            .expect_err("the child still uses the parent");
        let error = DataError::from(error);
        assert!(
            matches!(error, DataError::InvalidReference { .. }),
            "{error:?}"
        );
        let problem = error.problem();
        assert_eq!(
            (problem.status, problem.code.as_str()),
            (409, "invalid_reference")
        );
    }

    #[tokio::test]
    async fn a_trigger_of_the_application_stays_a_database_error() {
        let pool = database().await;
        let error = sqlx::query("insert into parent (id, name) values (2, 'admin')")
            .execute(&pool)
            .await
            .expect_err("the trigger refuses the name");
        let error = DataError::from(error);
        let DataError::Database(sqlx::Error::Database(database)) = &error else {
            panic!("{error:?}");
        };
        assert_eq!(database.code().as_deref(), Some("1811"));
        assert_eq!(error.problem().status, 500);
    }
}
