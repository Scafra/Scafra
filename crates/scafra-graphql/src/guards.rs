use async_graphql::{Context, Guard, Result};
use scafra::{AppError, AuthenticationChallenge, CurrentUser};

use crate::Failure;

fn allow(test: impl FnOnce(&CurrentUser) -> bool) -> Result<()> {
    let failure = match CurrentUser::current() {
        None => AppError::Unauthorized(AuthenticationChallenge::bearer()),
        Some(user) if test(&user) => return Ok(()),
        Some(_) => AppError::Forbidden,
    };
    Err(Failure::from(failure).into())
}

/// `#[graphql(guard = "SignedIn")]`: only for users that have signed in.
#[derive(Debug, Clone, Copy)]
pub struct SignedIn;

impl Guard for SignedIn {
    async fn check(&self, _: &Context<'_>) -> Result<()> {
        allow(|_| true)
    }
}

/// `#[graphql(guard = "HasRole(\"editor\")")]`: only for users with the role.
#[derive(Debug, Clone, Copy)]
pub struct HasRole(pub &'static str);

impl Guard for HasRole {
    async fn check(&self, _: &Context<'_>) -> Result<()> {
        allow(|user| user.has_role(self.0))
    }
}

/// `#[graphql(guard = "HasScope(\"books:write\")")]`: only for tokens with the
/// scope.
#[derive(Debug, Clone, Copy)]
pub struct HasScope(pub &'static str);

impl Guard for HasScope {
    async fn check(&self, _: &Context<'_>) -> Result<()> {
        allow(|user| user.has_scope(self.0))
    }
}
