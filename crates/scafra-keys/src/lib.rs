#![forbid(unsafe_code)]
#![warn(missing_docs)]
//! Keys instead of passwords.
//!
//! - [`ApiKeys`] are for programs. A key belongs to a user, can do less than
//!   the user, and ends at a time.
//! - `Passkeys`, with the feature `passkeys`, are for people. The secret stays
//!   in the phone or the computer of the user, so nobody can steal it from the
//!   application, and it only works on the pages that it was made for.
//!
//! Both are in the main database of the application.

pub mod api;
#[cfg(feature = "passkeys")]
pub mod passkeys;

pub use api::{ApiKey, ApiKeys, NewApiKey, NewKey};
#[cfg(feature = "passkeys")]
pub use passkeys::{Passkey, PasskeyError, PasskeySettings, Passkeys};

scafra::module!();
