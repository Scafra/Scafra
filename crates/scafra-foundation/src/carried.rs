//! What a request knows, for work that goes on after its answer.
//!
//! Middleware keeps who is calling, and for whom, in task-local values around
//! the route. A web socket, a stream of events and the body of a gRPC answer
//! are polled after the route has returned, outside those values. They take
//! a [`RequestContext`] while the request runs, and poll their work inside it.
//!
//! A login ends: the work ends with it.

use std::{
    future::Future,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    time::SystemTime,
};

use crate::AppRuntime;

/// Takes a value of the running request. `None` when it has none.
#[doc(hidden)]
pub type Capture = fn() -> Option<Carried>;

/// What the extensions of an application carry. Each adds its own with
/// `runtime.change::<Carriers>(|carriers| carriers.add("name", capture))`.
#[doc(hidden)]
#[derive(Clone, Default)]
pub struct Carriers(Vec<(&'static str, Capture)>);

impl Carriers {
    /// Adds a value by its name, once also when a router is made again.
    pub fn add(&mut self, name: &'static str, capture: Capture) {
        if !self.0.iter().any(|(known, _)| *known == name) {
            self.0.push((name, capture));
        }
    }
}

type Enter = Box<dyn Fn(&mut dyn FnMut()) + Send + Sync>;

/// What work after the answer does when its login runs out, from
/// `server.login_expiry`. `true` keeps it running without a user; by default it
/// ends.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, Default)]
pub struct KeepAfterExpiry(pub bool);

/// One task-local value of a request, taken along.
#[doc(hidden)]
pub struct Carried {
    enter: Enter,
    ends: Option<SystemTime>,
}

impl Carried {
    /// `enter` runs the function that it is given with the value set, such as
    /// with `LocalKey::sync_scope`.
    pub fn new(enter: impl Fn(&mut dyn FnMut()) + Send + Sync + 'static) -> Self {
        Self {
            enter: Box::new(enter),
            ends: None,
        }
    }

    /// The value is good until then, such as a login.
    pub fn until(mut self, ends: Option<SystemTime>) -> Self {
        self.ends = ends;
        self
    }
}

/// The login that the work was for has run out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the login has expired")]
pub struct Expired;

/// Everything that the running request knows, for later.
#[doc(hidden)]
#[derive(Default)]
pub struct RequestContext {
    application: Option<Arc<AppRuntime>>,
    carried: Vec<Carried>,
    /// The work goes on without a user when the login runs out.
    keeps_running: bool,
}

impl std::fmt::Debug for RequestContext {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RequestContext")
            .field("carried", &self.carried.len())
            .field("ends", &self.ends())
            .finish_non_exhaustive()
    }
}

impl RequestContext {
    /// Takes what the running request knows.
    pub fn capture() -> Self {
        let Some(application) = crate::current::application() else {
            return Self::default();
        };
        let carriers = application.get::<Carriers>().unwrap_or_default();
        let carried = carriers
            .0
            .iter()
            .filter_map(|(_, capture)| capture())
            .collect();
        let keeps_running = application.get::<KeepAfterExpiry>().unwrap_or_default().0;
        Self {
            application: Some(application),
            carried,
            keeps_running,
        }
    }

    /// When the first value that ends runs out.
    pub fn ends(&self) -> Option<SystemTime> {
        self.carried.iter().filter_map(|carried| carried.ends).min()
    }

    /// The clock of the application, which a test moves.
    pub fn clock(&self) -> crate::clock::Clock {
        self.application
            .as_ref()
            .map(|application| application.clock())
            .unwrap_or_default()
    }

    /// Waits until the first value runs out, or forever. Forever too when the
    /// application keeps such work running; it has no user then.
    pub fn expiry(&self) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        match self.ends().filter(|_| !self.keeps_running) {
            Some(ends) => {
                let clock = self.clock();
                Box::pin(async move { clock.sleep_until(ends).await })
            }
            None => Box::pin(std::future::pending()),
        }
    }

    /// Runs `work` with the values set. `None` when a value did not run it.
    pub fn enter<R>(&self, work: impl FnOnce() -> R) -> Option<R> {
        let mut work = Some(work);
        let mut output = None;
        let mut innermost = || {
            if let Some(work) = work.take() {
                output = Some(work());
            }
        };
        self.enter_from(0, &mut innermost);
        output
    }

    fn enter_from(&self, index: usize, innermost: &mut dyn FnMut()) {
        let Some(carried) = self.carried.get(index) else {
            return match &self.application {
                Some(application) => {
                    crate::current::sync_within(Arc::clone(application), innermost)
                }
                None => innermost(),
            };
        };
        (carried.enter)(&mut || self.enter_from(index + 1, innermost));
    }

    /// Polls `inner` with the values set, until the login runs out.
    pub fn within<T>(self, inner: T) -> Within<T> {
        let ends = self.ends().filter(|_| !self.keeps_running);
        let expiry = ends.map(|_| self.expiry());
        Within {
            expiry,
            expired: false,
            inner: Box::pin(inner),
            context: self,
        }
    }
}

/// Work, a stream or a body that is polled inside a [`RequestContext`].
pub struct Within<T> {
    context: RequestContext,
    expiry: Option<Pin<Box<dyn Future<Output = ()> + Send>>>,
    expired: bool,
    inner: Pin<Box<T>>,
}

impl<T> std::fmt::Debug for Within<T> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Within")
            .field("context", &self.context)
            .field("expired", &self.expired)
            .finish_non_exhaustive()
    }
}

impl<T> Within<T> {
    /// Polls the inner value with `poll`. When the login has run out, the
    /// inner value is polled no more, and the answer is [`Expired`].
    ///
    /// The time is compared after each poll, also one that had something, so
    /// a stream that is always ready still ends. A poll at the moment of
    /// expiry finds no user, so the work can say goodbye but not act.
    pub fn poll_with<R>(
        &mut self,
        context: &mut Context<'_>,
        poll: impl FnOnce(Pin<&mut T>, &mut Context<'_>) -> Poll<R>,
    ) -> Poll<Result<R, Expired>> {
        if self.expired {
            return Poll::Ready(Err(Expired));
        }
        let inner = self.inner.as_mut();
        // Work that could not be given its values does not run without them.
        let Some(polled) = self.context.enter(|| poll(inner, context)) else {
            self.expired = true;
            return Poll::Ready(Err(Expired));
        };
        if let Some(expiry) = &mut self.expiry {
            if expiry.as_mut().poll(context).is_ready() {
                self.expired = true;
                if polled.is_pending() {
                    return Poll::Ready(Err(Expired));
                }
            }
        }
        polled.map(Ok)
    }

    /// The inner value.
    pub fn get_ref(&self) -> &T {
        &self.inner
    }

    /// Whether the login has run out.
    pub fn is_expired(&self) -> bool {
        self.expired
    }
}

impl<T: Future> Future for Within<T> {
    type Output = Result<T::Output, Expired>;

    fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        self.get_mut().poll_with(context, Future::poll)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::clock::TestClock;

    tokio::task_local! {
        static NAME: &'static str;
    }

    fn name() -> Option<&'static str> {
        NAME.try_with(|name| *name).ok()
    }

    fn carry_name() -> Option<Carried> {
        let name = NAME.try_with(|name| *name).ok()?;
        Some(Carried::new(move |work: &mut dyn FnMut()| {
            NAME.sync_scope(name, work)
        }))
    }

    #[tokio::test]
    async fn values_of_the_request_are_known_later() {
        let application = Arc::new(AppRuntime::default());
        application.change::<Carriers>(|carriers| carriers.add("name", carry_name));
        application.change::<Carriers>(|carriers| carriers.add("name", carry_name));
        let carriers = application.get::<Carriers>().unwrap_or_default();
        assert_eq!(carriers.0.len(), 1, "once");
        let context = crate::current::within(
            Arc::clone(&application),
            NAME.scope("ada", async { RequestContext::capture() }),
        )
        .await;
        assert_eq!(name(), None);
        let later = context.within(async {
            tokio::task::yield_now().await;
            (name(), crate::current::application().is_some())
        });
        assert_eq!(later.await, Ok((Some("ada"), true)));
    }

    #[tokio::test]
    async fn work_ends_when_the_login_ends() {
        let application = Arc::new(AppRuntime::default());
        let clock = TestClock::new();
        application.set_clock(clock.clock());
        let ending = |ends| RequestContext {
            application: Some(Arc::clone(&application)),
            carried: vec![Carried::new(|work| work()).until(Some(ends))],
            keeps_running: false,
        };
        let ended = ending(clock.now() - Duration::from_secs(1));
        let pending = std::future::pending::<()>;
        assert_eq!(ended.within(pending()).await, Err(Expired));

        let context = ending(clock.now() + Duration::from_secs(60));
        assert_eq!(context.ends(), Some(clock.now() + Duration::from_secs(60)));
        let work = tokio::spawn(context.within(pending()));
        tokio::task::yield_now().await;
        clock.advance(Duration::from_secs(59));
        tokio::task::yield_now().await;
        assert!(!work.is_finished());
        clock.advance(Duration::from_secs(1));
        let ended = tokio::time::timeout(Duration::from_secs(10), work).await;
        assert_eq!(ended.ok().and_then(Result::ok), Some(Err(Expired)));
    }

    #[tokio::test]
    async fn work_can_be_kept_running_without_the_login() {
        let application = Arc::new(AppRuntime::default());
        let clock = TestClock::new();
        application.set_clock(clock.clock());
        application.share(KeepAfterExpiry(true));
        let ends = clock.now() + Duration::from_secs(60);
        let carry: Capture =
            || Some(Carried::new(|work| work()).until(Some(SystemTime::UNIX_EPOCH)));
        application.change::<Carriers>(|carriers| carriers.add("login", carry));
        let context =
            crate::current::within(application, async { RequestContext::capture() }).await;
        assert!(context.ends().is_some_and(|known| known < ends));
        // The login ended long ago, and the work still runs.
        assert_eq!(context.within(async { 1 }).await, Ok(1));
    }

    #[tokio::test]
    async fn a_stream_that_is_always_ready_still_ends() {
        let application = Arc::new(AppRuntime::default());
        let clock = TestClock::new();
        application.set_clock(clock.clock());
        let context = RequestContext {
            application: Some(application),
            carried: vec![Carried::new(|work| work()).until(Some(clock.now()))],
            keeps_running: false,
        };
        let mut within = context.within(());
        let waker = std::task::Waker::noop();
        let mut poll_context = Context::from_waker(waker);
        let ready = |_: Pin<&mut ()>, _: &mut Context<'_>| Poll::Ready(1);
        // The poll at the moment of expiry has its answer, and is the last.
        assert_eq!(
            within.poll_with(&mut poll_context, ready),
            Poll::Ready(Ok(1))
        );
        assert_eq!(
            within.poll_with(&mut poll_context, ready),
            Poll::Ready(Err(Expired))
        );
    }

    #[tokio::test]
    async fn work_without_its_values_does_not_run() {
        let context = RequestContext {
            application: None,
            carried: vec![Carried::new(|_work| {})],
            keeps_running: false,
        };
        assert_eq!(context.within(async { 1 }).await, Err(Expired));
    }
}
