//! Errors on their way through SeaORM.

use std::sync::{Arc, Mutex, PoisonError};

use sea_orm::{DbErr, RuntimeErr};

use crate::DataError;

/// SeaORM has no place for the errors of others, except as the source of a
/// failed conversion.
#[derive(Debug, thiserror::Error)]
#[error("{text}")]
struct Carried {
    text: String,
    error: Mutex<Option<DataError>>,
}

/// Carries an error through SeaORM, so that it comes out as it was.
pub fn carry(error: DataError) -> DbErr {
    DbErr::TryIntoErr {
        from: "scafra::DataError",
        into: "sea_orm::DbErr",
        source: Arc::new(Carried {
            text: error.to_string(),
            error: Mutex::new(Some(error)),
        }),
    }
}

impl From<DbErr> for DataError {
    fn from(error: DbErr) -> Self {
        match error {
            DbErr::RecordNotFound(_) | DbErr::RecordNotUpdated => Self::NotFound,
            DbErr::Conn(RuntimeErr::SqlxError(error))
            | DbErr::Exec(RuntimeErr::SqlxError(error))
            | DbErr::Query(RuntimeErr::SqlxError(error)) => match Arc::try_unwrap(error) {
                Ok(error) => error.into(),
                Err(shared) => Self::Other(Box::new(shared)),
            },
            DbErr::TryIntoErr { ref source, .. } => source
                .downcast_ref::<Carried>()
                .and_then(|carried| {
                    let mut kept = carried.error.lock().unwrap_or_else(PoisonError::into_inner);
                    kept.take()
                })
                .unwrap_or_else(|| Self::Other(Box::new(error))),
            error => Self::Other(Box::new(error)),
        }
    }
}
