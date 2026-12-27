//! What a flag is.

use serde_json::Value;

mod sealed {
    pub trait Sealed {}
}

/// A type that a flag can have.
pub trait FlagValue: sealed::Sealed + Copy + Send + Sync + 'static {
    /// What the application gets.
    type Owned: Clone + std::fmt::Debug + PartialEq;
    /// The word for the type, for people.
    const KIND: &'static str;
    /// The value in the code.
    fn owned(self) -> Self::Owned;
    /// A value from a rule. `None` when it has another type.
    fn read(value: &Value) -> Option<Self::Owned>;
    /// The value in the code, for people.
    fn json(self) -> Value;
}

macro_rules! kinds {
    ($($kind:ty => $owned:ty, $name:literal, $read:expr;)+) => {$(
        impl sealed::Sealed for $kind {}
        impl FlagValue for $kind {
            type Owned = $owned;
            const KIND: &'static str = $name;
            fn owned(self) -> $owned {
                self.into()
            }
            fn read(value: &Value) -> Option<$owned> {
                $read(value)
            }
            fn json(self) -> Value {
                self.into()
            }
        }
    )+};
}

kinds! {
    bool => bool, "yes or no", Value::as_bool;
    i64 => i64, "whole number", Value::as_i64;
    f64 => f64, "number", Value::as_f64;
    &'static str => String, "text", |value: &Value| value.as_str().map(str::to_owned);
}

/// A flag, which [`flags!`](crate::flags) declares.
#[derive(Debug)]
pub struct Flag<T> {
    pub(crate) constant: &'static str,
    pub(crate) default: T,
}

impl<T: Copy> Flag<T> {
    #[doc(hidden)]
    pub const fn new(constant: &'static str, default: T) -> Self {
        Self { constant, default }
    }

    /// The name in the configuration.
    pub fn name(&self) -> String {
        self.constant.to_ascii_lowercase()
    }
}

trait HasDefault {
    fn default_json(&self) -> Value;
}

impl<T: FlagValue> HasDefault for Flag<T> {
    fn default_json(&self) -> Value {
        self.default.json()
    }
}

/// A flag without its type, for the list of all.
#[doc(hidden)]
#[derive(Clone, Copy)]
pub struct Known {
    pub(crate) constant: &'static str,
    pub(crate) text: &'static str,
    pub(crate) kind: &'static str,
    pub(crate) fits: fn(&Value) -> bool,
    flag: &'static (dyn HasDefault + Sync),
}

impl Known {
    pub const fn new<T: FlagValue>(flag: &'static Flag<T>, text: &'static str) -> Self {
        Self {
            constant: flag.constant,
            text,
            kind: T::KIND,
            fits: |value| T::read(value).is_some(),
            flag,
        }
    }

    pub(crate) fn name(&self) -> String {
        self.constant.to_ascii_lowercase()
    }

    pub(crate) fn default(&self) -> Value {
        self.flag.default_json()
    }
}

inventory::collect!(Known);
