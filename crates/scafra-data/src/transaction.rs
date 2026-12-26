use std::time::Duration;

/// How much a transaction sees of others that run at the same time.
///
/// SQLite always gives the strongest level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Isolation {
    /// Sees what others have saved, also when it changes between two queries.
    ReadCommitted,
    /// Sees the same rows each time.
    RepeatableRead,
    /// As if the transactions ran one after another. The database can stop one
    /// of them; [`DataError::is_retryable`](crate::DataError::is_retryable)
    /// tells when trying again makes sense.
    Serializable,
}

/// Whether a transaction can change something.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Access {
    /// It can read and write.
    #[default]
    ReadWrite,
    /// The database rejects every change.
    ReadOnly,
}

/// The settings of a transaction. `#[transactional(...)]` takes the same.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TransactionOptions {
    /// `None` is the setting of the database.
    pub isolation: Option<Isolation>,
    /// Whether it can change something.
    pub access: Access,
    /// Rolls back when the work is not done in time.
    pub timeout: Option<Duration>,
}

impl TransactionOptions {
    /// What the database does by itself.
    pub const fn new() -> Self {
        Self {
            isolation: None,
            access: Access::ReadWrite,
            timeout: None,
        }
    }

    /// How much it sees of other transactions.
    pub const fn isolation(mut self, level: Isolation) -> Self {
        self.isolation = Some(level);
        self
    }

    /// It can only read, so it can use a replica.
    pub const fn read_only(mut self) -> Self {
        self.access = Access::ReadOnly;
        self
    }

    /// How long it may take.
    pub const fn timeout(mut self, limit: Duration) -> Self {
        self.timeout = Some(limit);
        self
    }
}
