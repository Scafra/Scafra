//! Work that can fail for a while: another service, a database or a file.
//!
//! ```ignore
//! #[retry(attempts = 4, delay = "200ms", when = PriceError::is_temporary)]
//! #[circuit_breaker(failures = 5, open = "30s")]
//! #[concurrency(20)]
//! #[fallback(last_known)]
//! async fn price(&self, item: ItemId) -> Result<Price, PriceError> { ... }
//! ```
//!
//! They work on every async function that returns a `Result`. The order in the
//! source does not matter: a fallback sees the error of the last attempt, each
//! attempt is counted by the circuit breaker, and only attempts that run take
//! one of the places.

use std::{
    collections::BTreeMap,
    future::Future,
    sync::{
        atomic::{AtomicU64, AtomicUsize, Ordering},
        Arc, Mutex, OnceLock, PoisonError, RwLock, Weak,
    },
    time::{Duration, SystemTime},
};

use serde_json::json;

use crate::{
    clock::Clock,
    correlation::random_id,
    metrics::{Counter, Metrics},
    report::{Input, Report},
};

/// How often work is done again, and how long to wait in between.
///
/// The wait doubles each time, up to `longest_delay`. Half of it is random, so
/// that everybody who failed at the same time does not come back at the same
/// time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Retry {
    /// All attempts, so 1 means that nothing is done again.
    pub attempts: u32,
    /// How long to wait before the second attempt. It doubles each time.
    pub delay: Duration,
    /// The wait never becomes longer than this.
    pub longest_delay: Duration,
}

impl Retry {
    /// One attempt only.
    pub const NEVER: Self = Self::new(1);

    /// So many attempts, the first one included.
    pub const fn new(attempts: u32) -> Self {
        Self {
            attempts,
            delay: Duration::from_millis(100),
            longest_delay: Duration::from_secs(10),
        }
    }

    /// How long to wait between the attempts.
    pub const fn with_delay(mut self, first: Duration, longest: Duration) -> Self {
        self.delay = first;
        self.longest_delay = longest;
        self
    }

    /// The wait after so many attempts that failed.
    fn wait(&self, failed: u32) -> Duration {
        let doubled = 2_u32.saturating_pow(failed.saturating_sub(1).min(20));
        let whole = self
            .delay
            .saturating_mul(doubled)
            .min(self.longest_delay.max(self.delay));
        whole / 2 + (whole / 2).mul_f64(random())
    }
}

/// A number from 0 to 1. It only spreads work, and is not a secret.
fn random() -> f64 {
    let digits = random_id();
    let number = u32::from_str_radix(&digits[..8], 16).unwrap_or_default();
    f64::from(number) / f64::from(u32::MAX)
}

/// Stops calling what does not work, so that it can recover and callers do not
/// wait for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CircuitBreaker {
    /// So many failures in a row open the circuit.
    pub failures: u32,
    /// How long nothing is called. Then one call is let through as a trial.
    pub open: Duration,
}

/// What protects one function or one service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Policy {
    /// How often it is tried again.
    pub retry: Retry,
    /// Stops calling something that does not work.
    pub circuit: Option<CircuitBreaker>,
    /// So many calls run at the same time. The others are refused.
    pub concurrency: Option<usize>,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            retry: Retry::NEVER,
            circuit: None,
            concurrency: None,
        }
    }
}

/// The work did not run. An error of your own is made from it with `From`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Rejected {
    /// It failed too often, so it is not called for a while.
    #[error("`{name}` failed too often, and is not called for a while")]
    CircuitOpen {
        /// The name of the policy.
        name: &'static str,
    },
    /// Too many calls are running already.
    #[error("`{name}` has as many calls as it is allowed at the same time")]
    Busy {
        /// The name of the policy.
        name: &'static str,
    },
}

/// The error of the last attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Failed<E> {
    /// The last error.
    pub error: E,
    /// `false` when the same call can work later.
    pub for_good: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum State {
    #[default]
    Closed,
    Open {
        since: SystemTime,
    },
    /// One trial is running.
    HalfOpen,
}

impl State {
    const fn name(self) -> &'static str {
        match self {
            Self::Closed => "closed",
            Self::Open { .. } => "open",
            Self::HalfOpen => "half_open",
        }
    }
}

#[derive(Debug, Default)]
struct Circuit {
    state: State,
    in_a_row: u32,
}

/// The state of one protected function or service in one application.
pub struct Guard {
    name: &'static str,
    policy: Policy,
    clock: Clock,
    circuit: Mutex<Circuit>,
    running: AtomicUsize,
    calls: AtomicU64,
    failures: AtomicU64,
    retries: AtomicU64,
    rejected: AtomicU64,
    fallbacks: AtomicU64,
    counter: Option<Counter>,
}

impl std::fmt::Debug for Guard {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Guard")
            .field("name", &self.name)
            .field("circuit", &self.circuit_state())
            .finish_non_exhaustive()
    }
}

/// One attempt that runs. Dropping it without an outcome, as when the caller
/// stops waiting, counts as a failure: a service that is too slow does not
/// work either.
struct Attempt<'a> {
    guard: &'a Guard,
    is_trial: bool,
    done: bool,
}

impl Attempt<'_> {
    fn finish(mut self, works: bool) {
        self.done = true;
        self.guard.record(works, self.is_trial);
    }
}

impl Drop for Attempt<'_> {
    fn drop(&mut self) {
        self.guard.running.fetch_sub(1, Ordering::AcqRel);
        if !self.done {
            self.guard.record(false, self.is_trial);
        }
    }
}

impl Guard {
    /// A guard outside an application, which nobody measures.
    pub fn new(name: &'static str, policy: Policy) -> Self {
        Self::with(name, policy, Clock::system(), None)
    }

    fn with(name: &'static str, policy: Policy, clock: Clock, counter: Option<Counter>) -> Self {
        Self {
            name,
            policy,
            clock,
            circuit: Mutex::default(),
            running: AtomicUsize::new(0),
            calls: AtomicU64::new(0),
            failures: AtomicU64::new(0),
            retries: AtomicU64::new(0),
            rejected: AtomicU64::new(0),
            fallbacks: AtomicU64::new(0),
            counter,
        }
    }

    /// What was asked for.
    pub fn policy(&self) -> &Policy {
        &self.policy
    }

    /// `closed`, `open` or `half_open`.
    pub fn circuit_state(&self) -> &'static str {
        self.lock().state.name()
    }

    /// Closes the circuit, for people who know that the service is back.
    pub fn close(&self) {
        *self.lock() = Circuit::default();
    }

    /// Runs `work` until it succeeds, fails for good, or has failed as often as
    /// the policy allows. `is_temporary` says which errors can go away: only
    /// they are tried again, and only they count as failures.
    pub async fn run<T, E, F>(
        &self,
        work: impl FnMut() -> F,
        is_temporary: impl Fn(&E) -> bool,
    ) -> Result<T, E>
    where
        E: From<Rejected>,
        F: Future<Output = Result<T, E>>,
    {
        self.protect(self.policy.retry, work, is_temporary)
            .await
            .map_err(|failed| failed.error)
    }

    /// [`run`](Self::run) with a number of attempts for this call.
    pub async fn protect<T, E, F>(
        &self,
        retry: Retry,
        work: impl FnMut() -> F,
        is_temporary: impl Fn(&E) -> bool,
    ) -> Result<T, Failed<E>>
    where
        E: From<Rejected>,
        F: Future<Output = Result<T, E>>,
    {
        let admit = || self.admit().map_err(E::from);
        self.attempts(retry, admit, work, is_temporary).await
    }

    /// Only tries again, so the error does not need to know [`Rejected`].
    #[doc(hidden)]
    pub async fn repeat<T, E, F>(
        &self,
        retry: Retry,
        work: impl FnMut() -> F,
        is_temporary: impl Fn(&E) -> bool,
    ) -> Result<T, Failed<E>>
    where
        F: Future<Output = Result<T, E>>,
    {
        let admit = || {
            self.running.fetch_add(1, Ordering::AcqRel);
            Ok(self.attempt(false))
        };
        self.attempts(retry, admit, work, is_temporary).await
    }

    async fn attempts<'a, T, E, F>(
        &'a self,
        retry: Retry,
        admit: impl Fn() -> Result<Attempt<'a>, E>,
        mut work: impl FnMut() -> F,
        is_temporary: impl Fn(&E) -> bool,
    ) -> Result<T, Failed<E>>
    where
        F: Future<Output = Result<T, E>>,
    {
        let mut attempts = 0;
        loop {
            let attempt = admit().map_err(|error| {
                self.count("rejected", &self.rejected);
                Failed {
                    error,
                    for_good: false,
                }
            })?;
            attempts += 1;
            let result = work().await;
            let temporary = result.as_ref().err().is_some_and(&is_temporary);
            attempt.finish(!temporary);
            match result {
                Ok(value) => {
                    self.count("ok", &self.calls);
                    return Ok(value);
                }
                Err(error) if !temporary || attempts >= retry.attempts => {
                    self.calls.fetch_add(1, Ordering::Relaxed);
                    self.count("error", &self.failures);
                    return Err(Failed {
                        error,
                        for_good: !temporary,
                    });
                }
                Err(_) => {
                    self.count("retry", &self.retries);
                    tokio::time::sleep(retry.wait(attempts)).await;
                }
            }
        }
    }

    /// Counts that something else was used in place of the result.
    #[doc(hidden)]
    pub fn fell_back(&self) {
        self.count("fallback", &self.fallbacks);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Circuit> {
        self.circuit.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn count(&self, outcome: &'static str, number: &AtomicU64) {
        number.fetch_add(1, Ordering::Relaxed);
        if let Some(counter) = &self.counter {
            counter.add(1, &[("name", self.name), ("outcome", outcome)]);
        }
    }

    fn admit(&self) -> Result<Attempt<'_>, Rejected> {
        let running = self.running.fetch_add(1, Ordering::AcqRel);
        let refuse = |rejected| {
            self.running.fetch_sub(1, Ordering::AcqRel);
            Err(rejected)
        };
        if self.policy.concurrency.is_some_and(|most| running >= most) {
            return refuse(Rejected::Busy { name: self.name });
        }
        let is_trial = match self.trial() {
            Ok(is_trial) => is_trial,
            Err(rejected) => return refuse(rejected),
        };
        Ok(self.attempt(is_trial))
    }

    /// The caller has counted it as running.
    const fn attempt(&self, is_trial: bool) -> Attempt<'_> {
        Attempt {
            guard: self,
            is_trial,
            done: false,
        }
    }

    /// Whether this attempt decides if the circuit closes again.
    fn trial(&self) -> Result<bool, Rejected> {
        let Some(breaker) = &self.policy.circuit else {
            return Ok(false);
        };
        let open = Rejected::CircuitOpen { name: self.name };
        let mut circuit = self.lock();
        match circuit.state {
            State::Closed => Ok(false),
            State::HalfOpen => Err(open),
            State::Open { since } => {
                let waited = self.clock.now().duration_since(since).unwrap_or_default();
                if waited < breaker.open {
                    return Err(open);
                }
                circuit.state = State::HalfOpen;
                Ok(true)
            }
        }
    }

    fn record(&self, works: bool, is_trial: bool) {
        let Some(breaker) = &self.policy.circuit else {
            return;
        };
        let mut circuit = self.lock();
        // What began before the circuit opened says nothing new.
        if !is_trial && circuit.state != State::Closed {
            return;
        }
        if works {
            if is_trial {
                tracing::info!(name = self.name, "the circuit is closed again");
            }
            *circuit = Circuit::default();
            return;
        }
        circuit.in_a_row += 1;
        if is_trial || circuit.in_a_row >= breaker.failures {
            tracing::warn!(
                name = self.name,
                failures = circuit.in_a_row,
                seconds = breaker.open.as_secs(),
                "the circuit is open, and nothing is called for a while"
            );
            circuit.state = State::Open {
                since: self.clock.now(),
            };
        }
    }
}

/// Every guard of one application, by name.
#[derive(Default)]
pub struct Guards {
    all: RwLock<BTreeMap<&'static str, Arc<Guard>>>,
    clock: OnceLock<Clock>,
}

impl Guards {
    pub(crate) fn set_clock(&self, clock: Clock) {
        let _ = self.clock.set(clock);
    }

    /// The guard with this name. The first policy for a name wins.
    pub(crate) fn guard(
        &self,
        name: &'static str,
        policy: Policy,
        metrics: &Metrics,
    ) -> Arc<Guard> {
        if let Some(guard) = self.read().get(name) {
            return Arc::clone(guard);
        }
        let mut all = self.all.write().unwrap_or_else(PoisonError::into_inner);
        let new = || {
            let counter = metrics.counter(
                "scafra.resilience.calls",
                "Outcomes of protected functions and services.",
            );
            let clock = self.clock.get().cloned().unwrap_or_default();
            let guard = Arc::new(Guard::with(name, policy, clock, Some(counter)));
            measure(metrics, &guard);
            guard
        };
        Arc::clone(all.entry(name).or_insert_with(new))
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, BTreeMap<&'static str, Arc<Guard>>> {
        self.all.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn describe(&self) -> serde_json::Value {
        self.read()
            .values()
            .map(|guard| {
                let number = |number: &AtomicU64| number.load(Ordering::Relaxed);
                json!({
                    "name": guard.name,
                    "circuit": guard.policy.circuit.map(|_| guard.circuit_state()),
                    "running": guard.running.load(Ordering::Relaxed),
                    "atMost": guard.policy.concurrency,
                    "calls": number(&guard.calls),
                    "failures": number(&guard.failures),
                    "retries": number(&guard.retries),
                    "rejected": number(&guard.rejected),
                    "fallbacks": number(&guard.fallbacks),
                })
            })
            .collect()
    }
}

fn measure(metrics: &Metrics, guard: &Arc<Guard>) {
    // The metrics hold the guards, so a guard must not hold the metrics.
    let read = |guard: &Arc<Guard>, read: fn(&Guard) -> f64| {
        let guard: Weak<Guard> = Arc::downgrade(guard);
        move || guard.upgrade().map_or(0.0, |guard| read(&guard))
    };
    let labels = [("name", guard.name)];
    if guard.policy.circuit.is_some() {
        metrics.register_gauge(
            "scafra.resilience.circuit",
            "0 is closed, 1 is a trial, and 2 is open.",
            &labels,
            read(guard, |guard| match guard.lock().state {
                State::Closed => 0.0,
                State::HalfOpen => 1.0,
                State::Open { .. } => 2.0,
            }),
        );
    }
    metrics.register_gauge(
        "scafra.resilience.running",
        "Calls that run now.",
        &labels,
        read(guard, |guard| {
            u32::try_from(guard.running.load(Ordering::Relaxed)).map_or(f64::MAX, f64::from)
        }),
    );
}

/// The guard of a function in the current application.
#[doc(hidden)]
pub fn guard(name: &'static str, policy: Policy) -> Arc<Guard> {
    crate::measure::current().map_or_else(
        || {
            // Without an application every call is on its own.
            Arc::new(Guard::new(name, policy))
        },
        |metrics| metrics.guard(name, policy),
    )
}

/// The page in the Dev UI, and the report under `/actuator`.
#[doc(hidden)]
pub fn report(metrics: &Arc<Metrics>) -> Report {
    let (read, closed) = (Arc::clone(metrics), Arc::clone(metrics));
    Report::new("resilience", "Resilience", move || {
        let all = read.guards().describe();
        async move { all }
    })
    .action_with(
        "close",
        "Close the circuit",
        Input::Row("name".into()),
        move |input| {
            let name = input["name"].as_str().unwrap_or_default().to_owned();
            let guard = closed.guards().read().get(name.as_str()).cloned();
            async move {
                let guard = guard.ok_or("write {\"name\": \"payments\"}")?;
                guard.close();
                Ok(json!({"name": name, "circuit": guard.circuit_state()}))
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicU32;

    use super::*;
    use crate::clock::TestClock;

    #[derive(Debug, PartialEq)]
    enum Failure {
        Temporary,
        ForGood,
        Rejected(Rejected),
    }

    impl From<Rejected> for Failure {
        fn from(rejected: Rejected) -> Self {
            Self::Rejected(rejected)
        }
    }

    fn quick(attempts: u32) -> Retry {
        Retry::new(attempts).with_delay(Duration::from_millis(2), Duration::from_millis(4))
    }

    fn is_temporary(error: &Failure) -> bool {
        *error == Failure::Temporary
    }

    async fn failing(guard: &Guard, error: fn() -> Failure) -> (u32, Failure) {
        let times = AtomicU32::new(0);
        let work = || async {
            times.fetch_add(1, Ordering::Relaxed);
            Err::<(), _>(error())
        };
        let error = guard.run(work, is_temporary).await.unwrap_err();
        (times.into_inner(), error)
    }

    #[tokio::test]
    async fn only_errors_that_can_go_away_are_tried_again() {
        let guard = Guard::new(
            "test",
            Policy {
                retry: quick(3),
                ..Policy::default()
            },
        );
        assert_eq!(
            failing(&guard, || Failure::Temporary).await,
            (3, Failure::Temporary)
        );
        assert_eq!(
            failing(&guard, || Failure::ForGood).await,
            (1, Failure::ForGood)
        );
    }

    #[test]
    fn the_wait_grows_and_differs() {
        let retry = Retry::new(9).with_delay(Duration::from_secs(1), Duration::from_secs(5));
        for (failed, longest) in [(1, 1), (2, 2), (3, 4), (4, 5), (40, 5)] {
            let wait = retry.wait(failed).as_secs_f64();
            let longest = f64::from(longest);
            assert!(
                (longest / 2.0..=longest).contains(&wait),
                "{failed}: {wait}"
            );
        }
        assert_ne!(retry.wait(4), retry.wait(4));
    }

    #[tokio::test]
    async fn an_open_circuit_lets_one_trial_through_when_the_time_has_passed() {
        let clock = TestClock::new();
        let policy = Policy {
            circuit: Some(CircuitBreaker {
                failures: 2,
                open: Duration::from_secs(30),
            }),
            ..Policy::default()
        };
        let guard = Guard::with("test", policy, clock.clock(), None);
        let open = Failure::Rejected(Rejected::CircuitOpen { name: "test" });

        // An answer such as "not found" says that the service works.
        for _ in 0..5 {
            failing(&guard, || Failure::ForGood).await;
        }
        assert_eq!(guard.circuit_state(), "closed");
        for _ in 0..2 {
            failing(&guard, || Failure::Temporary).await;
        }
        assert_eq!(failing(&guard, || Failure::Temporary).await, (0, open));

        clock.advance(Duration::from_secs(31));
        assert_eq!(failing(&guard, || Failure::Temporary).await.0, 1);
        assert_eq!(guard.circuit_state(), "open");

        clock.advance(Duration::from_secs(31));
        let trial = async {
            assert_eq!(guard.circuit_state(), "half_open");
            assert_eq!(failing(&guard, || Failure::Temporary).await.0, 0);
            Ok::<_, Failure>(())
        };
        let mut trial = Some(trial);
        let work = || trial.take().expect("one trial");
        assert_eq!(guard.run(work, is_temporary).await, Ok(()));
        assert_eq!(guard.circuit_state(), "closed");
    }

    #[tokio::test]
    async fn no_more_than_the_limit_run_at_the_same_time() {
        let policy = Policy {
            concurrency: Some(1),
            ..Policy::default()
        };
        let guard = Guard::new("test", policy);
        let outer = guard.run(
            || async {
                let busy = Failure::Rejected(Rejected::Busy { name: "test" });
                assert_eq!(failing(&guard, || Failure::ForGood).await, (0, busy));
                Ok::<_, Failure>(())
            },
            is_temporary,
        );
        assert_eq!(outer.await, Ok(()));
        assert_eq!(failing(&guard, || Failure::ForGood).await.0, 1);
    }
}
