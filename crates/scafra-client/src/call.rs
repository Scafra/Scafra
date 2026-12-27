//! One call: its arguments, and what comes back.

use std::{
    collections::{BTreeMap, VecDeque},
    fmt::Write as _,
    time::Duration,
};

use axum::{body::Bytes, Form};
use reqwest::{
    header::{HeaderMap, HeaderName, HeaderValue, CONTENT_TYPE},
    Method, StatusCode,
};
use scafra::{prelude::*, resilience::Retry, web::ValidSource, Created};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::Value;
use url::Url;

use crate::{Client, ClientError, Refusal};

/// A call that has not been sent yet.
#[must_use = "a call does nothing until it is sent"]
#[derive(Debug, Clone)]
pub struct Call {
    pub(crate) client: Client,
    pub(crate) method: Method,
    pub(crate) target: Target,
    named: BTreeMap<String, String>,
    in_order: VecDeque<String>,
    pub(crate) query: Vec<String>,
    pub(crate) headers: HeaderMap,
    pub(crate) body: Option<Bytes>,
    pub(crate) retry: Option<Retry>,
    pub(crate) timeout: Option<Duration>,
}

#[derive(Debug, Clone)]
pub(crate) enum Target {
    /// A path of the service, such as `/orders/{id}`.
    Route(&'static str),
    Url(Url),
}

impl Call {
    pub(crate) fn new(client: Client, method: Method, target: Target) -> Self {
        Self {
            client,
            method,
            target,
            named: BTreeMap::new(),
            in_order: VecDeque::new(),
            query: Vec::new(),
            headers: HeaderMap::new(),
            body: None,
            retry: None,
            timeout: None,
        }
    }

    fn invalid(&self, reason: impl Into<String>) -> ClientError {
        ClientError::Argument {
            client: self.client.name(),
            reason: reason.into(),
        }
    }

    /// The value of `{name}` in the path.
    pub fn path_value(mut self, name: &str, value: &impl Serialize) -> Result<Self, ClientError> {
        let value = self.text(value)?;
        self.named.insert(name.to_owned(), value);
        Ok(self)
    }

    /// One value, several in their order, or a struct with their names.
    fn path_values(mut self, values: &impl Serialize) -> Result<Self, ClientError> {
        match self.value(values)? {
            Value::Object(values) => {
                for (name, value) in values {
                    let value = self.text(&value)?;
                    self.named.insert(name, value);
                }
            }
            Value::Array(values) => {
                for value in values {
                    let value = self.text(&value)?;
                    self.in_order.push_back(value);
                }
            }
            value => {
                let value = self.text(&value)?;
                self.in_order.push_back(value);
            }
        }
        Ok(self)
    }

    fn value(&self, value: &impl Serialize) -> Result<Value, ClientError> {
        serde_json::to_value(value).map_err(|error| self.invalid(error.to_string()))
    }

    fn text(&self, value: &impl Serialize) -> Result<String, ClientError> {
        match self.value(value)? {
            Value::String(text) => Ok(text),
            Value::Number(number) => Ok(number.to_string()),
            Value::Bool(value) => Ok(value.to_string()),
            _ => Err(self.invalid("a value in a path is text, a number or a bool")),
        }
    }

    /// Adds the fields of a struct after `?`.
    pub fn query(mut self, values: &impl Serialize) -> Result<Self, ClientError> {
        let text =
            serde_urlencoded::to_string(values).map_err(|error| self.invalid(error.to_string()))?;
        if !text.is_empty() {
            self.query.push(text);
        }
        Ok(self)
    }

    /// Sends a value as JSON.
    pub fn json(mut self, value: &impl Serialize) -> Result<Self, ClientError> {
        let body = serde_json::to_vec(value).map_err(|error| self.invalid(error.to_string()))?;
        self.body = Some(body.into());
        self.headers
            .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        Ok(self)
    }

    /// Sends any body.
    pub fn body(mut self, content_type: &str, body: impl Into<Bytes>) -> Result<Self, ClientError> {
        self.body = Some(body.into());
        self.header("content-type", content_type)
    }

    /// Adds a header.
    pub fn header(mut self, name: &str, value: &str) -> Result<Self, ClientError> {
        let name = HeaderName::try_from(name).map_err(|error| self.invalid(error.to_string()))?;
        let value =
            HeaderValue::from_str(value).map_err(|error| self.invalid(error.to_string()))?;
        self.headers.insert(name, value);
        Ok(self)
    }

    /// Says that the call can be repeated, and how often it is tried.
    pub fn retry(mut self, retry: Retry) -> Self {
        self.retry = Some(retry);
        self
    }

    /// Another limit than the one of the client, for one attempt.
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }

    /// An answer that is not a success is an error.
    pub async fn send(self) -> Result<Answer, ClientError> {
        let client = self.client.clone();
        client.send(self).await
    }

    /// Begins a call whose answer comes in parts. The limit for one attempt is
    /// then how long each part may take, and nothing is tried again once the
    /// answer has begun.
    pub async fn stream(self) -> Result<AnswerParts, ClientError> {
        let client = self.client.clone();
        client.stream(self).await
    }

    /// The template of the path, for measurements.
    pub(crate) fn template(&self) -> &'static str {
        match self.target {
            Target::Route(route) => route,
            Target::Url(_) => "",
        }
    }

    pub(crate) fn url(&self, base: &Url) -> Result<Url, ClientError> {
        let mut url = match &self.target {
            Target::Url(url) => url.clone(),
            Target::Route(route) => {
                let path = self.fill(route)?;
                let mut url = base.clone();
                let before = url.path().trim_end_matches('/').to_owned();
                url.set_path(&format!("{before}{path}"));
                url
            }
        };
        if !self.query.is_empty() {
            let mut query = url.query().unwrap_or_default().to_owned();
            for more in &self.query {
                if !query.is_empty() {
                    query.push('&');
                }
                query.push_str(more);
            }
            url.set_query(Some(&query));
        }
        Ok(url)
    }

    fn fill(&self, route: &str) -> Result<String, ClientError> {
        let mut in_order = self.in_order.iter();
        let mut path = String::new();
        let mut rest = route;
        while let Some((before, after)) = rest.split_once('{') {
            path.push_str(before);
            let (name, after) = after
                .split_once('}')
                .ok_or_else(|| self.invalid("the path has a `{` without a `}`"))?;
            rest = after;
            let several = name.strip_prefix('*');
            let name = several.unwrap_or(name);
            let value = self
                .named
                .get(name)
                .or_else(|| in_order.next())
                .ok_or_else(|| self.invalid(format!("`{{{name}}}` has no value")))?;
            let parts = if several.is_some() {
                value.split('/').collect::<Vec<_>>()
            } else {
                vec![value.as_str()]
            };
            for (index, part) in parts.into_iter().enumerate() {
                // They would make it another path.
                if matches!(part, "" | "." | "..") {
                    return Err(
                        self.invalid(format!("the value of `{{{name}}}` cannot be `{part}`"))
                    );
                }
                if index > 0 {
                    path.push('/');
                }
                encode(part, &mut path);
            }
        }
        path.push_str(rest);
        Ok(path)
    }
}

/// Only what never has a meaning of its own stays as it is.
fn encode(text: &str, path: &mut String) {
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            path.push(char::from(byte));
        } else {
            let _ = write!(path, "%{byte:02X}");
        }
    }
}

/// A type that can be an argument of a method in `#[http_client]`.
#[diagnostic::on_unimplemented(
    message = "`{Self}` cannot be an argument of an HTTP client",
    note = "use `Path<T>`, `Query<T>`, `Json<T>`, `Form<T>`, `String`, `Bytes`, `HeaderMap`, or a name that is in the path"
)]
pub trait Argument {
    /// Puts the argument into the request.
    fn add_to(self, call: Call) -> Result<Call, ClientError>;
}

impl<T: Serialize> Argument for Path<T> {
    fn add_to(self, call: Call) -> Result<Call, ClientError> {
        call.path_values(&self.0)
    }
}

impl<T: Serialize> Argument for Query<T> {
    fn add_to(self, call: Call) -> Result<Call, ClientError> {
        call.query(&self.0)
    }
}

impl<T: Serialize> Argument for Json<T> {
    fn add_to(self, call: Call) -> Result<Call, ClientError> {
        call.json(&self.0)
    }
}

/// A form without files.
impl<T: Serialize> Argument for Form<T> {
    fn add_to(self, call: Call) -> Result<Call, ClientError> {
        let body = serde_urlencoded::to_string(&self.0)
            .map_err(|error| call.invalid(error.to_string()))?;
        call.body("application/x-www-form-urlencoded", body)
    }
}

/// The body, as it is.
impl Argument for String {
    fn add_to(self, call: Call) -> Result<Call, ClientError> {
        call.body("text/plain; charset=utf-8", self)
    }
}

/// The body, as it is. A `HeaderMap` after it can say what it is.
impl Argument for Bytes {
    fn add_to(self, call: Call) -> Result<Call, ClientError> {
        call.body("application/octet-stream", self)
    }
}

/// The rules are checked by the service, not before the call.
impl<E: ValidSource + From<E::Value> + Argument> Argument for Valid<E> {
    fn add_to(self, call: Call) -> Result<Call, ClientError> {
        E::from(self.0).add_to(call)
    }
}

impl Argument for HeaderMap {
    fn add_to(self, mut call: Call) -> Result<Call, ClientError> {
        call.headers.extend(self);
        Ok(call)
    }
}

impl<A: Argument> Argument for Option<A> {
    fn add_to(self, call: Call) -> Result<Call, ClientError> {
        match self {
            Some(argument) => argument.add_to(call),
            None => Ok(call),
        }
    }
}

/// An answer that is a success.
#[derive(Debug, Clone)]
pub struct Answer {
    pub(crate) client: &'static str,
    /// The status.
    pub status: StatusCode,
    /// The headers.
    pub headers: HeaderMap,
    /// The body.
    pub body: Bytes,
}

impl Answer {
    /// The body as a value.
    pub fn json<T: DeserializeOwned>(&self) -> Result<T, ClientError> {
        serde_json::from_slice(&self.body).map_err(|error| ClientError::Answer {
            client: self.client,
            // The message of the error can quote the answer.
            reason: format!(
                "expected {}, and it is not at line {} column {}",
                std::any::type_name::<T>(),
                error.line(),
                error.column()
            ),
        })
    }

    /// The body as text.
    pub fn text(&self) -> Result<String, ClientError> {
        String::from_utf8(self.body.to_vec()).map_err(|_| ClientError::Answer {
            client: self.client,
            reason: "it is not UTF-8".to_owned(),
        })
    }
}

/// An answer that comes in parts, from [`Call::stream`]. Dropping it ends the
/// connection.
pub struct AnswerParts {
    pub(crate) client: &'static str,
    /// The status.
    pub status: StatusCode,
    /// The headers.
    pub headers: HeaderMap,
    pub(crate) parts: Parts,
    pub(crate) limit: Duration,
    /// How much more is read.
    pub(crate) left: usize,
}

pub(crate) enum Parts {
    Network(Box<reqwest::Response>),
    /// From a test.
    Whole(Option<Bytes>),
}

impl std::fmt::Debug for AnswerParts {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AnswerParts")
            .field("client", &self.client)
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

impl AnswerParts {
    /// The next part, or `None` at the end. A part is what the network
    /// delivered, and can end in the middle of a character.
    pub async fn next(&mut self) -> Result<Option<Bytes>, ClientError> {
        let part = match &mut self.parts {
            Parts::Whole(whole) => whole.take(),
            Parts::Network(answer) => tokio::time::timeout(self.limit, answer.chunk())
                .await
                .map_err(|_| ClientError::Timeout(self.client))?
                .map_err(|error| crate::client::failed(self.client, error))?,
        };
        let Some(part) = part else {
            return Ok(None);
        };
        self.left = self
            .left
            .checked_sub(part.len())
            .ok_or_else(|| ClientError::Answer {
                client: self.client,
                reason: "it is larger than `max_answer_bytes`".to_owned(),
            })?;
        Ok(Some(part))
    }
}

/// A type that a method in `#[http_client]` can return.
#[diagnostic::on_unimplemented(
    message = "`{Self}` cannot be read from the answer of a service",
    note = "use `Json<T>`, `Option<Json<T>>`, `NoContent`, `String` or `Bytes`"
)]
pub trait FromAnswer: Sized {
    /// Reads what the function returns.
    fn from_answer(answer: Answer) -> Result<Self, ClientError>;

    /// What an answer that is not a success means, when that is not an error.
    fn from_refusal(_refusal: &Refusal) -> Option<Self> {
        None
    }
}

impl<T: DeserializeOwned> FromAnswer for Json<T> {
    fn from_answer(answer: Answer) -> Result<Self, ClientError> {
        answer.json().map(Self)
    }
}

impl<T: DeserializeOwned> FromAnswer for Created<T> {
    fn from_answer(answer: Answer) -> Result<Self, ClientError> {
        answer.json().map(Self::new)
    }
}

impl FromAnswer for NoContent {
    fn from_answer(_answer: Answer) -> Result<Self, ClientError> {
        Ok(Self)
    }
}

impl FromAnswer for () {
    fn from_answer(_answer: Answer) -> Result<Self, ClientError> {
        Ok(())
    }
}

impl FromAnswer for String {
    fn from_answer(answer: Answer) -> Result<Self, ClientError> {
        answer.text()
    }
}

impl FromAnswer for Bytes {
    fn from_answer(answer: Answer) -> Result<Self, ClientError> {
        Ok(answer.body)
    }
}

impl FromAnswer for Answer {
    fn from_answer(answer: Answer) -> Result<Self, ClientError> {
        Ok(answer)
    }
}

/// `404` is `None`.
impl<T: FromAnswer> FromAnswer for Option<T> {
    fn from_answer(answer: Answer) -> Result<Self, ClientError> {
        T::from_answer(answer).map(Some)
    }

    fn from_refusal(refusal: &Refusal) -> Option<Self> {
        (refusal.status == 404).then_some(None)
    }
}

/// The return type of a method: a `Result` whose error is made from
/// [`ClientError`].
#[diagnostic::on_unimplemented(
    message = "a method of an HTTP client returns a `Result`, and not `{Self}`",
    note = "for example `Result<Json<Payment>, ClientError>`"
)]
pub trait Returned {
    /// Makes the result of the function.
    fn read(answer: Result<Answer, ClientError>) -> Self;
}

impl<T: FromAnswer, E: From<ClientError>> Returned for Result<T, E> {
    fn read(answer: Result<Answer, ClientError>) -> Self {
        let value = match answer {
            Ok(answer) => T::from_answer(answer),
            Err(ClientError::Refused(refusal)) => {
                T::from_refusal(&refusal).ok_or(ClientError::Refused(refusal))
            }
            Err(error) => Err(error),
        };
        value.map_err(E::from)
    }
}
