//! Components from another crate.

use std::sync::Arc;

use scafra::{provides, service};

pub trait Greeter: Send + Sync {
    fn greet(&self, name: &str) -> String;
}

pub struct Punctuation(pub String);

/// Used unless the application has its own.
#[provides(default)]
pub fn punctuation() -> Punctuation {
    Punctuation("!".to_owned())
}

#[service]
pub struct PoliteGreeter {
    punctuation: Arc<Punctuation>,
}

impl Greeter for PoliteGreeter {
    fn greet(&self, name: &str) -> String {
        format!("Good day, {name}{}", self.punctuation.0)
    }
}

scafra::module!();
