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
            tracing::debug!(detail = %error, "database error detail");
            tracing::error!(
                error_kind = "database",
                code = database_code(&error).as_deref(),
                reason = reason(&error),
                "a database operation failed; see `scafra explain {}`",
                error.code()
            );
        }
        Self::Problem(problem.into())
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
