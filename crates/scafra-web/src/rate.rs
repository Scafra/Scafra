//! Limits on how often a client can call.

use std::{
    collections::HashMap,
    future::Future,
    net::{IpAddr, Ipv6Addr},
    pin::Pin,
    sync::{Arc, Mutex, PoisonError},
    task::{Context, Poll},
    time::Duration,
};

use axum::{
    extract::{MatchedPath, Request},
    http::{header, request::Parts, HeaderName, HeaderValue},
    response::{IntoResponse, Response},
};
use scafra_foundation::AppRuntime;

use crate::{client::client_ip, Problem};

/// Whom a limit counts.
#[derive(Clone, Copy)]
enum Key {
    Ip,
    User,
    Custom(fn(&Parts) -> Option<String>),
}

/// How often a route can be called. Write it as
/// `#[limits(rate = "5/1m", by = ip)]`, or use it as a layer.
///
/// The calls can come at once, and then one more for each part of the time that
/// passes: `60/1m` allows 60 calls, and after them one each second. The answer
/// to the others is 429 with `Retry-After`.
#[derive(Clone, Copy)]
pub struct RateLimit {
    requests: u32,
    per: Duration,
    key: Key,
    /// A name that keeps limits apart, otherwise the route.
    name: Option<&'static str>,
}

impl std::fmt::Debug for RateLimit {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RateLimit")
            .field("requests", &self.requests)
            .field("per", &self.per)
            .finish_non_exhaustive()
    }
}

impl RateLimit {
    /// Counts each address by itself, and the 64 bits of an IPv6 network as one.
    pub const fn new(requests: u32, per: Duration) -> Self {
        Self {
            requests: if requests == 0 { 1 } else { requests },
            per,
            key: Key::Ip,
            name: None,
        }
    }

    /// Counts each signed-in user, and the address of the others.
    pub const fn by_user(mut self) -> Self {
        self.key = Key::User;
        self
    }

    /// Counts what `key` answers. `None` is not limited.
    pub const fn by(mut self, key: fn(&Parts) -> Option<String>) -> Self {
        self.key = Key::Custom(key);
        self
    }

    pub(crate) const fn named(mut self, name: &'static str) -> Self {
        self.name = Some(name);
        self
    }

    fn key(&self, parts: &Parts) -> Option<String> {
        let network = || format!("ip:{}", network_of(client_ip(&parts.extensions).0));
        let who = match self.key {
            Key::Ip => network(),
            #[cfg_attr(not(feature = "security"), allow(clippy::unnecessary_literal_unwrap))]
            Key::User => {
                #[cfg(feature = "security")]
                let user = parts
                    .extensions
                    .get::<scafra_security::CurrentUser>()
                    .map(|user| {
                        // The length keeps `a/b` in `c` apart from `b` in `c/a`.
                        let tenant = user.tenant().unwrap_or_default();
                        let name = user.name().unwrap_or("token");
                        format!("user:{}:{tenant}/{name}", tenant.len())
                    });
                #[cfg(not(feature = "security"))]
                let user: Option<String> = None;
                user.unwrap_or_else(network)
            }
            Key::Custom(key) => format!("key:{}", key(parts)?),
        };
        Some(match self.name {
            Some(name) => format!("{name}|{who}"),
            None => {
                let route = parts
                    .extensions
                    .get::<MatchedPath>()
                    .map_or(parts.uri.path(), MatchedPath::as_str);
                format!("{} {route}|{who}", parts.method)
            }
        })
    }

    /// `Err` holds the answer to a client that calls too often.
    pub(crate) async fn check(&self, parts: &Parts) -> Result<(), Response> {
        let Some(key) = self.key(parts) else {
            return Ok(());
        };
        let runtime = parts.extensions.get::<Arc<AppRuntime>>();
        let now = runtime.map_or_else(scafra_foundation::clock::Clock::system, |runtime| {
            runtime.clock()
        });
        let call = RateCall {
            key: &key,
            requests: self.requests,
            per: self.per,
            now: now.unix_millis(),
        };
        let shared = runtime.and_then(|runtime| runtime.get::<Arc<dyn RateStore>>());
        let allowed = match shared {
            Some(store) => match store.take(call).await {
                Ok(decision) => decision,
                Err(error) => {
                    // Each instance counts by itself until the store answers.
                    tracing::warn!(%error, "the shared rate limits are not available");
                    LOCAL.take(call)
                }
            },
            None => match runtime.and_then(|runtime| runtime.get::<Arc<LocalRates>>()) {
                Some(local) => local.take(call),
                None => LOCAL.take(call),
            },
        };
        if allowed.is_zero() {
            return Ok(());
        }
        let seconds = allowed.as_millis().div_ceil(1000).max(1);
        let mut response = Problem::new(429, "too_many_requests")
            .title("Too Many Requests")
            .detail(format!("try again in {seconds} s"))
            .into_response();
        let headers = response.headers_mut();
        if let Ok(value) = HeaderValue::from_str(&seconds.to_string()) {
            headers.insert(header::RETRY_AFTER, value);
        }
        let policy = format!("\"default\";q={};w={}", self.requests, self.per.as_secs());
        if let Ok(value) = HeaderValue::from_str(&policy) {
            headers.insert(HeaderName::from_static("ratelimit-policy"), value);
        }
        Err(response)
    }
}

/// Whoever has one IPv6 address has the rest of its network too, at least 2^64
/// of them, and could use a new one for each call.
fn network_of(address: IpAddr) -> IpAddr {
    match address {
        IpAddr::V4(_) => address,
        IpAddr::V6(address) => {
            let [a, b, c, d, ..] = address.segments();
            Ipv6Addr::new(a, b, c, d, 0, 0, 0, 0).into()
        }
    }
}

/// One call that is counted.
#[derive(Debug, Clone, Copy)]
pub struct RateCall<'a> {
    /// Who asks, and for what.
    pub key: &'a str,
    /// How many are allowed.
    pub requests: u32,
    /// In how long.
    pub per: Duration,
    /// Milliseconds since 1970.
    pub now: i64,
}

impl RateCall<'_> {
    /// The next state of a counter, or how long to wait.
    ///
    /// This is the generic cell rate algorithm: the state is the time when all
    /// calls so far would have come at an even pace. A store has to read and
    /// write it in one step.
    pub fn decide(&self, state: Option<i64>) -> Result<i64, Duration> {
        let period = i64::try_from(self.per.as_millis()).unwrap_or(i64::MAX);
        let step = (period / i64::from(self.requests)).max(1);
        let next = state.unwrap_or(self.now).max(self.now).saturating_add(step);
        let too_early = next.saturating_sub(period).saturating_sub(self.now);
        if too_early > 0 {
            Err(Duration::from_millis(too_early.unsigned_abs()))
        } else {
            Ok(next)
        }
    }
}

/// Zero when a call is allowed, and otherwise the time to wait.
pub type RateAnswer = Result<Duration, Box<dyn std::error::Error + Send + Sync>>;

/// Counts calls for every instance of the application.
///
/// `scafra-redis` has one: set `redis.rate_limits: true`. Give your own to the
/// application with `Extension::share`.
pub trait RateStore: Send + Sync {
    /// Zero when the call is allowed, and otherwise the time to wait.
    fn take<'a>(
        &'a self,
        call: RateCall<'a>,
    ) -> Pin<Box<dyn Future<Output = RateAnswer> + Send + 'a>>;
}

/// The counters of one instance.
#[derive(Default)]
pub(crate) struct LocalRates(Mutex<HashMap<String, i64>>);

static LOCAL: std::sync::LazyLock<LocalRates> = std::sync::LazyLock::new(LocalRates::default);

/// Counters that are kept before the finished ones are removed.
const TIDY_AT: usize = 10_000;

/// More clients than this at once share what is left.
const MOST: usize = 200_000;

impl LocalRates {
    fn take(&self, call: RateCall<'_>) -> Duration {
        let mut counters = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if counters.len() >= TIDY_AT && counters.len().is_power_of_two() || counters.len() >= MOST {
            counters.retain(|_, state| *state > call.now);
        }
        let key = if counters.len() >= MOST && !counters.contains_key(call.key) {
            "everyone else"
        } else {
            call.key
        };
        match call.decide(counters.get(key).copied()) {
            Ok(state) => {
                match counters.get_mut(key) {
                    Some(counter) => *counter = state,
                    None => {
                        counters.insert(key.to_owned(), state);
                    }
                }
                Duration::ZERO
            }
            Err(wait) => wait,
        }
    }
}

impl<S> tower::Layer<S> for RateLimit {
    type Service = RateLimited<S>;

    fn layer(&self, inner: S) -> Self::Service {
        RateLimited {
            limit: *self,
            inner,
        }
    }
}

/// Made by [`RateLimit`].
#[derive(Debug, Clone)]
pub struct RateLimited<S> {
    limit: RateLimit,
    inner: S,
}

impl<S> tower::Service<Request> for RateLimited<S>
where
    S: tower::Service<Request, Response = Response> + Clone + Send + 'static,
    S::Future: Send,
{
    type Response = Response;
    type Error = S::Error;
    type Future = Pin<Box<dyn Future<Output = Result<Response, S::Error>> + Send>>;

    fn poll_ready(&mut self, context: &mut Context<'_>) -> Poll<Result<(), S::Error>> {
        self.inner.poll_ready(context)
    }

    fn call(&mut self, request: Request) -> Self::Future {
        let limit = self.limit;
        // The clone is not the one that was asked whether it is ready.
        let clone = self.inner.clone();
        let mut inner = std::mem::replace(&mut self.inner, clone);
        Box::pin(async move {
            let (parts, body) = request.into_parts();
            match limit.check(&parts).await {
                Ok(()) => inner.call(Request::from_parts(parts, body)).await,
                Err(response) => Ok(response),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_burst_is_allowed_and_then_an_even_pace() {
        let rates = LocalRates::default();
        let take = |now| {
            rates.take(RateCall {
                key: "ada",
                requests: 3,
                per: Duration::from_secs(60),
                now,
            })
        };
        assert_eq!([take(0), take(0), take(0)], [Duration::ZERO; 3]);
        assert_eq!(take(5_000), Duration::from_secs(15));
        // One third of the minute gives one call.
        assert_eq!(take(20_000), Duration::ZERO);
        assert_eq!(take(20_000), Duration::from_secs(20));
        assert_eq!([take(90_000), take(90_000)], [Duration::ZERO; 2]);
    }

    #[test]
    fn an_ipv6_network_is_one_client() {
        let network = |address: &str| network_of(address.parse().unwrap()).to_string();
        assert_eq!(network("203.0.113.7"), "203.0.113.7");
        assert_eq!(network("2001:db8:1:2:3:4:5:6"), "2001:db8:1:2::");
        assert_eq!(network("2001:db8:1:2:ffff::1"), "2001:db8:1:2::");
        assert_ne!(network("2001:db8:1:3::1"), "2001:db8:1:2::");
    }

    #[test]
    fn many_clients_do_not_fill_the_memory() {
        let rates = LocalRates::default();
        for client in 0..(MOST + 5_000) as i64 {
            rates.take(RateCall {
                key: &client.to_string(),
                requests: 1,
                per: Duration::from_secs(3600),
                now: client,
            });
        }
        let counters = rates.0.lock().unwrap_or_else(PoisonError::into_inner);
        assert!(counters.len() <= MOST + 1, "{}", counters.len());
    }
}
