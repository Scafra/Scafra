//! `#[idempotent]`: a call that is repeated gets the first answer again.

use std::{
    collections::HashMap,
    future::Future,
    pin::Pin,
    sync::{Arc, LazyLock, Mutex, PoisonError},
    task::{Context, Poll},
    time::Duration,
};

use axum::{
    body::{to_bytes, Body},
    extract::{MatchedPath, Request},
    http::{header, request::Parts, HeaderName, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use scafra_foundation::AppRuntime;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::Problem;

/// The header that a client sends, with a value that it makes up for each thing
/// that it wants to happen once, such as a UUID.
pub const IDEMPOTENCY_KEY: HeaderName = HeaderName::from_static("idempotency-key");

/// In the answer, when it is a repetition.
pub const REPLAYED: HeaderName = HeaderName::from_static("idempotency-replayed");

/// Longer answers are not kept, so a repeated call runs again.
const MOST: usize = 1 << 20;

/// An answer that is kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptAnswer {
    /// The status.
    pub status: u16,
    /// The headers.
    pub headers: Vec<(String, String)>,
    /// The body.
    pub body: Vec<u8>,
}

/// What a store knows about a key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Known {
    /// Nothing. The key now belongs to this call, until `finish`, `forget` or
    /// the end of the time.
    New,
    /// Another call with the key is not done.
    Running,
    /// The answer to the same request.
    Done(KeptAnswer),
    /// The key belongs to another request.
    Other,
}

type StoreError = Box<dyn std::error::Error + Send + Sync>;
type StoreFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, StoreError>> + Send + 'a>>;

/// Keeps answers for every instance of the application.
///
/// `scafra-redis` has one: set `redis.idempotency: true`. Give your own to the
/// application with `Extension::share`.
pub trait IdempotencyStore: Send + Sync {
    /// Looks the key up and takes it, in one step. `request` is a hash of the
    /// request, and `at_most` is how long the call can take.
    fn begin<'a>(
        &'a self,
        key: &'a str,
        request: &'a str,
        at_most: Duration,
    ) -> StoreFuture<'a, Known>;

    /// Keeps the answer for those that ask again.
    fn finish<'a>(
        &'a self,
        key: &'a str,
        request: &'a str,
        answer: KeptAnswer,
        keep: Duration,
    ) -> StoreFuture<'a, ()>;

    /// The call failed, and can be made again.
    fn forget<'a>(&'a self, key: &'a str) -> StoreFuture<'a, ()>;
}

/// The answers of one instance.
#[derive(Default)]
struct LocalAnswers(Mutex<Kept>);

#[derive(Default)]
struct Kept {
    entries: HashMap<String, Entry>,
    bytes: usize,
}

impl Kept {
    fn insert(&mut self, key: &str, entry: Entry) {
        self.remove(key);
        self.bytes += entry.size();
        self.entries.insert(key.to_owned(), entry);
    }

    fn remove(&mut self, key: &str) {
        if let Some(entry) = self.entries.remove(key) {
            self.bytes = self.bytes.saturating_sub(entry.size());
        }
    }

    fn is_full(&self) -> bool {
        self.entries.len() >= ANSWERS || self.bytes >= BYTES
    }

    fn tidy(&mut self, now: std::time::Instant) {
        self.entries.retain(|_, entry| entry.until > now);
        self.bytes = self.entries.values().map(Entry::size).sum();
    }
}

struct Entry {
    request: String,
    answer: Option<KeptAnswer>,
    until: std::time::Instant,
}

impl Entry {
    fn size(&self) -> usize {
        self.answer.as_ref().map_or(0, |answer| {
            let headers = answer.headers.iter();
            answer.body.len()
                + headers
                    .map(|(name, value)| name.len() + value.len())
                    .sum::<usize>()
        })
    }
}

static LOCAL: LazyLock<LocalAnswers> = LazyLock::new(LocalAnswers::default);

/// Answers that one instance keeps.
const ANSWERS: usize = 10_000;
/// Together they have at most this and those that run now. Without room the
/// next call gets 503, because it could not be kept from running twice.
const BYTES: usize = 64 << 20;

impl LocalAnswers {
    fn with<T>(&self, work: impl FnOnce(&mut Kept) -> T) -> T {
        work(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl IdempotencyStore for LocalAnswers {
    fn begin<'a>(
        &'a self,
        key: &'a str,
        request: &'a str,
        at_most: Duration,
    ) -> StoreFuture<'a, Known> {
        let now = std::time::Instant::now();
        let known = self.with(|kept| {
            if kept.is_full() {
                kept.tidy(now);
            }
            if let Some(entry) = kept.entries.get(key).filter(|entry| entry.until > now) {
                return Ok(match &entry.answer {
                    _ if entry.request != request => Known::Other,
                    Some(answer) => Known::Done(answer.clone()),
                    None => Known::Running,
                });
            }
            if kept.is_full() {
                return Err("too many answers are kept".into());
            }
            let entry = Entry {
                request: request.to_owned(),
                answer: None,
                until: now + at_most,
            };
            kept.insert(key, entry);
            Ok(Known::New)
        });
        Box::pin(std::future::ready(known))
    }

    fn finish<'a>(
        &'a self,
        key: &'a str,
        request: &'a str,
        answer: KeptAnswer,
        keep: Duration,
    ) -> StoreFuture<'a, ()> {
        let entry = Entry {
            request: request.to_owned(),
            answer: Some(answer),
            until: std::time::Instant::now() + keep,
        };
        self.with(|kept| kept.insert(key, entry));
        Box::pin(std::future::ready(Ok(())))
    }

    fn forget<'a>(&'a self, key: &'a str) -> StoreFuture<'a, ()> {
        self.with(|kept| kept.remove(key));
        Box::pin(std::future::ready(Ok(())))
    }
}

/// Runs a route once for each `Idempotency-Key`. Write it as `#[idempotent]`.
///
/// A repeated call gets the first answer. The answers to failures of the server
/// (5xx) are not kept, so such a call can be repeated for real. While the first
/// call runs, others with its key get 409, and a key that is used for another
/// request gets 422. The keys of each user are separate.
#[derive(Debug, Clone, Copy)]
pub struct Idempotent {
    keep: Duration,
    required: bool,
}

impl Default for Idempotent {
    fn default() -> Self {
        Self::new()
    }
}

impl Idempotent {
    /// Keeps answers for a day.
    pub const fn new() -> Self {
        Self {
            keep: Duration::from_secs(86_400),
            required: false,
        }
    }

    /// How long the answer is kept.
    pub const fn keep(mut self, keep: Duration) -> Self {
        self.keep = keep;
        self
    }

    /// Answers with 400 without the header.
    pub const fn required(mut self) -> Self {
        self.required = true;
        self
    }
}

/// How long the key belongs to a call whose instance stopped.
const LEASE: Duration = Duration::from_secs(120);

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The key of one user of one tenant on one route. What the client wrote is hashed, so it
/// has a fixed length.
fn full_key(parts: &Parts, key: &HeaderValue) -> String {
    #[cfg(feature = "security")]
    let user = parts
        .extensions
        .get::<scafra_security::CurrentUser>()
        .map(|user| {
            let tenant = user.tenant().unwrap_or_default();
            format!("user:{tenant}/{}", user.name().unwrap_or("token"))
        })
        .unwrap_or_default();
    #[cfg(not(feature = "security"))]
    let user = String::new();
    let customer = scafra_foundation::current::customer().unwrap_or_default();
    let route = parts
        .extensions
        .get::<MatchedPath>()
        .map_or(parts.uri.path(), MatchedPath::as_str);
    let mut hash = Sha256::new();
    for part in [
        user.as_bytes(),
        customer.as_bytes(),
        parts.method.as_str().as_bytes(),
        route.as_bytes(),
        key.as_bytes(),
    ] {
        hash.update((part.len() as u64).to_be_bytes());
        hash.update(part);
    }
    hex(&hash.finalize())
}

fn problem(status: u16, code: &str, title: &str, detail: &str) -> Response {
    Problem::new(status, code)
        .title(title)
        .detail(detail)
        .into_response()
}

/// Removes the key when the call ends without an answer, such as when the
/// client leaves or the function panics.
struct Unfinished {
    store: Arc<dyn IdempotencyStore>,
    key: Option<String>,
}

impl Drop for Unfinished {
    fn drop(&mut self) {
        let (Some(key), Ok(runtime)) = (self.key.take(), tokio::runtime::Handle::try_current())
        else {
            return;
        };
        let store = Arc::clone(&self.store);
        runtime.spawn(async move {
            if let Err(error) = store.forget(&key).await {
                tracing::warn!(%error, "the key of a call could not be removed");
            }
        });
    }
}

impl Idempotent {
    async fn run<S>(self, request: Request, inner: S) -> Result<Response, S::Error>
    where
        S: tower::Service<Request, Response = Response>,
    {
        let mut inner = inner;
        let Some(key) = request.headers().get(&IDEMPOTENCY_KEY).cloned() else {
            if self.required {
                return Ok(problem(
                    400,
                    "idempotency_key_required",
                    "Bad Request",
                    "send `Idempotency-Key` with a value that you use for this call only",
                ));
            }
            return inner.call(request).await;
        };
        if key.is_empty() || key.len() > 255 {
            return Ok(problem(
                400,
                "idempotency_key_invalid",
                "Bad Request",
                "`Idempotency-Key` must have from 1 to 255 characters",
            ));
        }
        let (parts, body) = request.into_parts();
        // The body has the ceiling of the application or the route.
        let Ok(body) = to_bytes(body, usize::MAX).await else {
            return Ok(StatusCode::PAYLOAD_TOO_LARGE.into_response());
        };
        let mut hash = Sha256::new();
        hash.update(parts.uri.to_string());
        hash.update([0]);
        hash.update(&body);
        let (key, hash) = (full_key(&parts, &key), hex(&hash.finalize()));
        let store = parts
            .extensions
            .get::<Arc<AppRuntime>>()
            .and_then(|runtime| runtime.get::<Arc<dyn IdempotencyStore>>())
            .unwrap_or_else(|| Arc::new(Local));
        match store.begin(&key, &hash, LEASE).await {
            Ok(Known::New) => {}
            Ok(Known::Done(answer)) => return Ok(replay(answer)),
            Ok(Known::Running) => {
                let mut response = problem(
                    409,
                    "idempotency_in_progress",
                    "Conflict",
                    "the first call with this key is not done; try again in a moment",
                );
                let headers = response.headers_mut();
                headers.insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
                return Ok(response);
            }
            Ok(Known::Other) => {
                return Ok(problem(
                    422,
                    "idempotency_key_reused",
                    "Unprocessable Content",
                    "the key was used for another request",
                ))
            }
            Err(error) => {
                // Running it could do the work twice.
                tracing::error!(%error, "the answers to repeated calls are not available");
                return Ok(problem(
                    503,
                    "idempotency_unavailable",
                    "Service Unavailable",
                    "try again in a moment",
                ));
            }
        }
        let mut unfinished = Unfinished {
            store: Arc::clone(&store),
            key: Some(key.clone()),
        };
        let request = Request::from_parts(parts, Body::from(body));
        let response = inner.call(request).await?;
        let size = http_body::Body::size_hint(response.body()).exact();
        if response.status().is_server_error() || size.is_none_or(|size| size > MOST as u64) {
            // Before the answer, so the client can repeat the call at once.
            match store.forget(&key).await {
                Ok(()) => unfinished.key = None,
                Err(error) => tracing::warn!(%error, "the key of a call could not be removed"),
            }
            return Ok(response);
        }
        let (parts, body) = response.into_parts();
        let Ok(body) = to_bytes(body, MOST).await else {
            return Ok(StatusCode::INTERNAL_SERVER_ERROR.into_response());
        };
        let headers = parts
            .headers
            .iter()
            // A session belongs to the first answer only.
            .filter(|(name, _)| **name != header::SET_COOKIE)
            .filter_map(|(name, value)| Some((name.to_string(), value.to_str().ok()?.to_owned())))
            .collect();
        let answer = KeptAnswer {
            status: parts.status.as_u16(),
            headers,
            body: body.to_vec(),
        };
        match store.finish(&key, &hash, answer, self.keep).await {
            Ok(()) => unfinished.key = None,
            Err(error) => {
                // The key stays taken for a while, so the work is not repeated
                // at once.
                unfinished.key = None;
                tracing::error!(%error, "the answer could not be kept for a repeated call");
            }
        }
        Ok(Response::from_parts(parts, Body::from(body)))
    }
}

/// The store of this instance.
struct Local;

impl IdempotencyStore for Local {
    fn begin<'a>(
        &'a self,
        key: &'a str,
        request: &'a str,
        at_most: Duration,
    ) -> StoreFuture<'a, Known> {
        LOCAL.begin(key, request, at_most)
    }

    fn finish<'a>(
        &'a self,
        key: &'a str,
        request: &'a str,
        answer: KeptAnswer,
        keep: Duration,
    ) -> StoreFuture<'a, ()> {
        LOCAL.finish(key, request, answer, keep)
    }

    fn forget<'a>(&'a self, key: &'a str) -> StoreFuture<'a, ()> {
        LOCAL.forget(key)
    }
}

fn replay(answer: KeptAnswer) -> Response {
    let mut response = Response::new(Body::from(answer.body));
    *response.status_mut() = StatusCode::from_u16(answer.status).unwrap_or(StatusCode::OK);
    let headers = response.headers_mut();
    for (name, value) in answer.headers {
        if let (Ok(name), Ok(value)) = (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(&value),
        ) {
            headers.append(name, value);
        }
    }
    headers.insert(REPLAYED, HeaderValue::from_static("true"));
    response
}

impl<S> tower::Layer<S> for Idempotent {
    type Service = IdempotentAnswer<S>;

    fn layer(&self, inner: S) -> Self::Service {
        IdempotentAnswer {
            options: *self,
            inner,
        }
    }
}

/// Made by [`Idempotent`].
#[derive(Debug, Clone)]
pub struct IdempotentAnswer<S> {
    options: Idempotent,
    inner: S,
}

impl<S> tower::Service<Request> for IdempotentAnswer<S>
where
    S: tower::Service<Request, Response = Response> + Clone + Send + 'static,
    S::Future: Send,
    S::Error: Send,
{
    type Response = Response;
    type Error = S::Error;
    type Future = Pin<Box<dyn Future<Output = Result<Response, S::Error>> + Send>>;

    fn poll_ready(&mut self, context: &mut Context<'_>) -> Poll<Result<(), S::Error>> {
        self.inner.poll_ready(context)
    }

    fn call(&mut self, request: Request) -> Self::Future {
        // The clone is not the one that was asked whether it is ready.
        let clone = self.inner.clone();
        let inner = std::mem::replace(&mut self.inner, clone);
        Box::pin(self.options.run(request, inner))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(size: usize) -> KeptAnswer {
        KeptAnswer {
            status: 200,
            headers: Vec::new(),
            body: vec![0; size],
        }
    }

    #[tokio::test]
    async fn large_answers_do_not_fill_the_memory() {
        let store = LocalAnswers::default();
        let day = Duration::from_secs(86_400);
        let mut kept = 0;
        while store.begin(&kept.to_string(), "a", day).await.is_ok() {
            let key = kept.to_string();
            store.finish(&key, "a", answer(MOST), day).await.unwrap();
            kept += 1;
        }
        assert_eq!(kept * MOST, BYTES);
        // What is kept still answers, and gives its room back.
        assert!(matches!(
            store.begin("0", "a", day).await.unwrap(),
            Known::Done(_)
        ));
        store.forget("0").await.unwrap();
        assert_eq!(store.begin("new", "a", day).await.unwrap(), Known::New);
        store.with(|kept| kept.tidy(std::time::Instant::now() + day * 2));
        store.with(|kept| assert_eq!((kept.bytes, kept.entries.len()), (0, 0)));
    }
}
