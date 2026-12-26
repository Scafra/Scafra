//! Switches for new features, that change while the application runs.
//!
//! ```ignore
//! scafra_flags::flags! {
//!     /// The new page for paying.
//!     pub NEW_CHECKOUT: bool = false;
//!     /// How many items a cart can have.
//!     pub MOST_ITEMS: i64 = 100;
//!     /// The text on the button.
//!     pub BUY_BUTTON: &str = "Buy";
//! }
//!
//! #[get("/checkout")]
//! async fn checkout(flags: Flags) -> Result<Response> {
//!     if flags.is_on(&NEW_CHECKOUT) {
//!         return new_checkout(flags.get(&BUY_BUTTON)).await;
//!     }
//!     old_checkout().await
//! }
//! ```
//!
//! The value in the code is for everybody until a rule says something else. A
//! rule is in the configuration, or is made while the application runs, which
//! wins:
//!
//! ```yaml
//! flags:
//!   rules:
//!     new_checkout: { roles: [staff], percent: 10 }
//!     most_items: { value: 200, tenants: [acme] }
//!     buy_button: { split: [{ value: Buy, percent: 50 }, { value: Get it, percent: 50 }] }
//! ```
//!
//! A name that no flag has, and a value of the wrong type, stop the start.
//!
//! # Who gets it
//!
//! `users`, `roles`, `tenants` and `percent` add up: here the staff and one of
//! ten other users have the new page. A user stays in or out while the
//! percentage grows, and each flag chooses others. Without any of them, the rule
//! is for everybody. `from` and `until` limit the time.
//!
//! [`Flags::is_on`] asks for the user of the request. Use [`Flags::details`] and
//! an [`Audience`] for others.
//!
//! # Changes while it runs
//!
//! With the feature `database`, the table `scafra_flags` has the rules that were
//! made while the application runs, and each instance sees a change within
//! `flags.refresh_ms`. Without it they are for this process, until it stops.
//! Change them with [`Flags::set`], in the Dev UI, or on the page of
//! `scafra-admin`. Each change is in the audit log.
//!
//! Asking takes no time: the rules are in memory, and a database that does not
//! answer changes nothing.
//!
//! # Other services
//!
//! The words and the reasons are those of [OpenFeature](https://openfeature.dev).
//! Provide `Arc<dyn FlagSource>` to ask a service such as flagd, Unleash or
//! LaunchDarkly instead. The code that uses the flags stays the same.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod component;
pub mod flag;
pub mod rule;

pub use component::{Flags, FlagsSettings};
pub use flag::{Flag, FlagValue};
pub use rule::{Audience, Part, Rule};

use serde_json::Value;

/// Why a flag has its value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Reason {
    /// There is no rule, or it is for others.
    Default,
    /// The rule is for everybody.
    Static,
    /// The rule names the user, a role or the tenant.
    TargetingMatch,
    /// The user is in the percentage.
    Split,
    /// The rule is turned off.
    Disabled,
    /// What the source answered is of another type, so the value is that in the
    /// code.
    Error,
}

impl Reason {
    /// The word in OpenFeature.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Default => "DEFAULT",
            Self::Static => "STATIC",
            Self::TargetingMatch => "TARGETING_MATCH",
            Self::Split => "SPLIT",
            Self::Disabled => "DISABLED",
            Self::Error => "ERROR",
        }
    }
}

/// The value of a flag for somebody, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Details<T> {
    /// What to use.
    pub value: T,
    /// Why.
    pub reason: Reason,
}

/// Answers for flags, instead of the rules in the configuration and the
/// database.
///
/// It is asked in the middle of a request, so it must know the answers: read
/// them from the service in the background.
pub trait FlagSource: Send + Sync {
    /// The value for somebody, and why. `None` is the value in the code.
    fn resolve(&self, flag: &str, audience: &Audience) -> Option<(Value, Reason)>;
}

/// Why a rule cannot be used.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum FlagError {
    /// No flag has this name.
    #[error("there is no flag `{0}`")]
    Unknown(String),
    /// The rule does not fit the flag.
    #[error("the rule for the flag `{0}` cannot be used: {1}")]
    Rule(String, String),
    /// Two flags have the same name.
    #[error("two flags are named `{0}`")]
    Twice(String),
    /// Another source answers for the flags, so they are changed there.
    #[error("the flags come from another service, and are changed there")]
    Elsewhere,
    /// The configuration cannot be read.
    #[error(transparent)]
    Config(#[from] scafra::ConfigError),
    /// The database did not save the rule.
    #[cfg(feature = "database")]
    #[error(transparent)]
    Data(#[from] scafra::DataError),
}

/// For [`flags!`].
#[doc(hidden)]
pub mod __private {
    pub use crate::flag::Known;
    pub use inventory;
}

/// Declares flags: a name, a type and the value without a rule.
///
/// The types are `bool`, `i64`, `f64` and `&str`. The name in the configuration
/// has small letters, and the comment is shown to those who change the flag.
#[macro_export]
macro_rules! flags {
    ($($(#[doc = $text:literal])* $visible:vis $name:ident: $kind:ty = $value:expr;)+) => {$(
        $(#[doc = $text])*
        $visible const $name: $crate::Flag<$kind> =
            $crate::Flag::new(::core::stringify!($name), $value);
        $crate::__private::inventory::submit! {
            $crate::__private::Known::new(&$name, ::core::concat!($($text),*))
        }
    )+};
}

scafra::module!();
