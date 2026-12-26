//! Users, access and the audit log.
//!
//! | Need | Use |
//! |---|---|
//! | Who is calling | [`CurrentUser`] as an argument |
//! | A role or a scope on a route | `#[roles("clerk")]`, `#[scopes("orders:write")]` |
//! | A rule about the user and the data | `#[authorize(can_edit(order))]` |
//! | A login that the browser remembers | the crate `scafra-session` |
//! | Passwords and second factors | [`Passwords`], [`totp`], with the feature `accounts` |
//! | A record of what happened | [`Audit`] |
//!
//! # Rules
//!
//! A rule is a function that answers yes or no. The compiler checks that it
//! gets what it asks for:
//!
//! ```ignore
//! fn can_edit(user: &CurrentUser, order: &Order) -> bool {
//!     user.has_role("clerk") || user.name() == Some(&order.customer)
//! }
//!
//! impl Orders {
//!     #[authorize(can_edit(order))]
//!     pub async fn change(&self, order: Order, change: Change) -> Result<Order> { ... }
//! }
//! ```
//!
//! It is checked wherever the function is called from. A job or a consumer has
//! no caller, so it is refused until it takes one with [`CurrentUser::run`].

pub use scafra_security::*;

use crate::__private::GraphContext;

#[doc(hidden)]
pub async fn default_audit(context: &GraphContext) -> Audit {
    Audit::new(std::sync::Arc::clone(context.runtime()))
}

#[cfg(feature = "accounts")]
#[doc(hidden)]
pub async fn default_passwords(context: &GraphContext) -> Result<Passwords, PasswordError> {
    let config = context
        .config()
        .map_err(|error| PasswordError::Failed(error.to_string()))?;
    Passwords::new(&config.security.passwords)
}
