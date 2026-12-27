//! The token that the caller of the current request proved itself with.

use std::future::Future;

use crate::Secret;

tokio::task_local! {
    static TOKEN: Option<Secret>;
}

/// Runs the work of a request whose token has been checked.
pub fn with_token<F: Future>(token: Option<Secret>, work: F) -> impl Future<Output = F::Output> {
    // A guard around a guard, such as for a merged router, knows no less.
    TOKEN.scope(token.or_else(self::token), work)
}

/// For a client that has been told to send the token on. `None` outside a
/// request, and when the caller did not use a token.
pub fn token() -> Option<Secret> {
    TOKEN.try_with(Clone::clone).ok().flatten()
}
