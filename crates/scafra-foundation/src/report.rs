//! What an application tells the people who run it.
//!
//! A report is a name and a function that returns JSON. It becomes an address
//! under `/actuator` when the configuration asks for it, and a page in the Dev
//! UI. Extensions add their own.

use std::{fmt, future::Future, pin::Pin, sync::Arc};

pub use serde_json::Value;

type Answer<T> = Pin<Box<dyn Future<Output = T> + Send>>;

/// Something that can be read while the application runs.
#[derive(Clone)]
pub struct Report {
    name: Arc<str>,
    title: Arc<str>,
    read: Arc<dyn Fn() -> Answer<Value> + Send + Sync>,
    actions: Vec<Action>,
    only_development: bool,
}

/// Something that can be done from a report.
#[derive(Clone)]
pub struct Action {
    name: Arc<str>,
    title: Arc<str>,
    input: Input,
    run: Arc<dyn Fn(Value) -> Answer<Result<Value, String>> + Send + Sync>,
}

/// What an action needs to know.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Input {
    /// It needs nothing.
    None,
    /// The value of this key in one row of the report.
    Row(Arc<str>),
    /// A text that the person writes, under this key.
    Text(Arc<str>),
    /// The value of the first key in one row, and a text that the person writes
    /// for it, under the second key.
    RowText(Arc<str>, Arc<str>),
}

impl fmt::Debug for Report {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Report")
            .field("name", &self.name)
            .field("actions", &self.actions)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for Action {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.name)
    }
}

impl Report {
    /// The name is part of an address, so it has small letters, digits and
    /// hyphens. The report must not contain secrets.
    pub fn new<F, Fut>(name: &str, title: &str, read: F) -> Self
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Value> + Send + 'static,
    {
        Self {
            name: name.into(),
            title: title.into(),
            read: Arc::new(move || Box::pin(read())),
            actions: Vec::new(),
            only_development: false,
        }
    }

    /// Adds something to do. The error is shown to the person.
    pub fn action<F, Fut>(self, name: &str, title: &str, run: F) -> Self
    where
        F: Fn(Value) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Value, String>> + Send + 'static,
    {
        self.action_with(name, title, Input::None, run)
    }

    /// Adds something to do with a row, or with a text. `run` gets an object
    /// with the key of the input.
    pub fn action_with<F, Fut>(mut self, name: &str, title: &str, input: Input, run: F) -> Self
    where
        F: Fn(Value) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Value, String>> + Send + 'static,
    {
        self.actions.push(Action {
            name: name.into(),
            title: title.into(),
            input,
            run: Arc::new(move |input| Box::pin(run(input))),
        });
        self
    }

    /// Keeps the report out of `/actuator`, for example because it shows the
    /// content of messages.
    pub fn only_for_development(mut self) -> Self {
        self.only_development = true;
        self
    }

    /// The name in the address.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The title for people.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// Whether it is missing in production.
    pub fn is_only_for_development(&self) -> bool {
        self.only_development
    }

    /// What it shows now.
    pub async fn read(&self) -> Value {
        (self.read)().await
    }

    /// What a person can do there.
    pub fn actions(&self) -> &[Action] {
        &self.actions
    }
}

impl Action {
    /// What a person must fill in first.
    pub fn input(&self) -> &Input {
        &self.input
    }

    /// The name in the address.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The text on the button.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// Does it. The error is shown to the person.
    pub async fn run(&self, input: Value) -> Result<Value, String> {
        (self.run)(input).await
    }
}
