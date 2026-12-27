use std::{collections::HashMap, sync::Mutex};

use scafra::prelude::*;

/// Two values of the same type.
pub struct Primary;
pub struct Replica;

#[provides]
#[qualifier(Primary)]
pub fn primary() -> String {
    "primary".to_owned()
}

#[provides]
#[qualifier(Replica)]
pub fn replica() -> String {
    "replica".to_owned()
}

/// A type from another crate, without a wrapper.
#[provides]
pub fn prices() -> HashMap<String, u32> {
    HashMap::from([("tea".to_owned(), 30)])
}

#[service]
pub struct Addresses {
    #[qualifier(Primary)]
    primary: Arc<String>,
    #[qualifier(Replica)]
    replica: Arc<String>,
}

impl Addresses {
    pub fn all(&self) -> String {
        format!("{} {}", self.primary, self.replica)
    }
}

/// What happened, in order.
#[derive(Default)]
pub struct Journal(pub Mutex<Vec<&'static str>>);

impl Journal {
    pub fn add(&self, entry: &'static str) {
        self.0.lock().unwrap().push(entry);
    }
}

#[provides]
pub fn journal() -> Journal {
    Journal::default()
}

#[on_start(order = 2)]
pub async fn second(journal: Arc<Journal>) {
    journal.add("start 2");
}

#[on_start(order = 1)]
pub async fn first(journal: Arc<Journal>) -> Result<(), std::io::Error> {
    journal.add("start 1");
    Ok(())
}

#[on_ready]
pub async fn ready(journal: Arc<Journal>) {
    journal.add("ready");
}

#[on_shutdown]
pub async fn stopping(journal: Arc<Journal>) {
    journal.add("shutdown");
}
