//! Services that a test makes up.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{Mutex, PoisonError},
};

use axum::body::Bytes;
use reqwest::{header::HeaderMap, StatusCode};
use scafra::prelude::*;
use serde::{de::DeserializeOwned, Serialize};

/// What a service answers in a test.
#[derive(Debug, Clone)]
pub struct Reply(pub(crate) Kind);

#[derive(Debug, Clone)]
pub(crate) enum Kind {
    Answer(StatusCode, HeaderMap, Bytes),
    Timeout,
    Unreachable,
}

impl Reply {
    /// `200 OK` with JSON.
    ///
    /// # Panics
    ///
    /// When the value cannot be written as JSON.
    pub fn json(value: &impl Serialize) -> Self {
        Self::status(200).with_json(value)
    }

    /// An answer without a body.
    ///
    /// # Panics
    ///
    /// When the number is not a status.
    pub fn status(status: u16) -> Self {
        let status = StatusCode::from_u16(status)
            .unwrap_or_else(|_| panic!("{status} is not the status of an answer"));
        Self(Kind::Answer(status, HeaderMap::new(), Bytes::new()))
    }

    /// # Panics
    ///
    /// When the value cannot be written as JSON.
    #[must_use]
    pub fn with_json(self, value: &impl Serialize) -> Self {
        let body = serde_json::to_vec(value)
            .unwrap_or_else(|error| panic!("the reply cannot be written as JSON: {error}"));
        let Self(Kind::Answer(status, headers, _)) = self else {
            return self;
        };
        Self(Kind::Answer(status, headers, body.into()))
    }

    /// `200 OK` with this text, such as server-sent events.
    pub fn text(body: impl Into<String>) -> Self {
        let body: String = body.into();
        Self(Kind::Answer(StatusCode::OK, HeaderMap::new(), body.into()))
    }

    /// The service takes too long.
    pub const fn timeout() -> Self {
        Self(Kind::Timeout)
    }

    /// Nobody answers at the address.
    pub const fn unreachable() -> Self {
        Self(Kind::Unreachable)
    }
}

/// A call as it was sent.
#[derive(Debug, Clone)]
pub struct SentRequest {
    /// Such as `GET`.
    pub method: String,
    /// The path, or the whole address for `PublicWeb`.
    pub path: String,
    /// What is after `?`.
    pub query: Option<String>,
    /// The headers.
    pub headers: HeaderMap,
    /// The body.
    pub body: Bytes,
}

impl SentRequest {
    /// # Panics
    ///
    /// When the body is something else.
    pub fn json<T: DeserializeOwned>(&self) -> T {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|error| panic!("the body of the call is not this type: {error}"))
    }

    /// The text of a header.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name)?.to_str().ok()
    }
}

/// Answers for the clients in a test. Nothing leaves the process.
///
/// ```ignore
/// let http = app.shared::<FakeHttp>();
/// http.answer("payments", "POST /payments", Reply::status(503));
/// http.answer("payments", "POST /payments", Reply::json(&payment));
///
/// app.post("/orders").json(&order).await.assert_status(201);
/// assert_eq!(http.sent("payments").len(), 2);
/// ```
#[derive(Debug, Clone, Default)]
pub struct FakeHttp(Arc<Mutex<Known>>);

#[derive(Debug, Default)]
struct Known {
    /// By client and `GET /path`.
    replies: BTreeMap<(String, String), VecDeque<Reply>>,
    sent: Vec<(&'static str, SentRequest)>,
    real: BTreeSet<String>,
}

impl FakeHttp {
    fn lock(&self) -> std::sync::MutexGuard<'_, Known> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Says what a client gets for `GET /payments/1`. A part of the path can be
    /// `*`. Several replies for the same call are given in their order, and the
    /// last of them stays.
    ///
    /// The client of `PublicWeb` is `public_web`, and its calls are written as
    /// `POST https://example.com/hook`.
    pub fn answer(&self, client: &str, call: &str, reply: Reply) {
        self.lock()
            .replies
            .entry((client.to_owned(), call.to_owned()))
            .or_default()
            .push_back(reply);
    }

    /// The calls of a client, the oldest first. Each attempt is one.
    pub fn sent(&self, client: &str) -> Vec<SentRequest> {
        self.lock()
            .sent
            .iter()
            .filter(|(name, _)| *name == client)
            .map(|(_, request)| request.clone())
            .collect()
    }

    /// Lets one client use the network, for a test with a real service.
    pub fn use_network(&self, client: &str) {
        self.lock().real.insert(client.to_owned());
    }

    /// `Ok(None)` when the call goes to the network. The error is the call that
    /// has no reply.
    pub(crate) fn reply(
        &self,
        client: &'static str,
        request: SentRequest,
    ) -> Result<Option<Reply>, String> {
        let mut known = self.lock();
        if known.real.contains(client) {
            return Ok(None);
        }
        let call = format!("{} {}", request.method, request.path);
        known.sent.push((client, request));
        let replies = known
            .replies
            .iter_mut()
            .filter(|((name, _), _)| name == client)
            .find(|((_, pattern), _)| fits(pattern, &call))
            .map(|(_, replies)| replies);
        let reply = replies.and_then(|replies| {
            if replies.len() > 1 {
                replies.pop_front()
            } else {
                replies.front().cloned()
            }
        });
        reply.map(Some).ok_or_else(|| format!("{client}: {call}"))
    }
}

fn fits(pattern: &str, call: &str) -> bool {
    let (pattern, call) = (pattern.split('/'), call.split('/'));
    pattern.clone().count() == call.clone().count()
        && pattern
            .zip(call)
            .all(|(pattern, part)| pattern == "*" || pattern == part)
}
