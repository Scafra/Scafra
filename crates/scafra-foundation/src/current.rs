//! The application that the running work belongs to.
//!
//! Attributes such as `#[timed]`, `#[retry]` and `#[cached]` are on functions
//! that do not take the application as an argument, so they ask here.

use std::{
    future::Future,
    sync::{Arc, PoisonError, RwLock, Weak},
};

use crate::AppRuntime;

tokio::task_local! {
    static CURRENT: Arc<AppRuntime>;
}

/// The application of this process. Several run at once only in tests.
static LAST: RwLock<Weak<AppRuntime>> = RwLock::new(Weak::new());

/// Runs work that belongs to one application, such as a request.
pub fn within<F: Future>(application: Arc<AppRuntime>, work: F) -> impl Future<Output = F::Output> {
    CURRENT.scope(application, work)
}

/// Runs a part of work that belongs to one application, such as one poll.
pub(crate) fn sync_within<R>(application: Arc<AppRuntime>, work: impl FnOnce() -> R) -> R {
    CURRENT.sync_scope(application, work)
}

#[doc(hidden)]
pub fn set_process_application(application: &Arc<AppRuntime>) {
    *LAST.write().unwrap_or_else(PoisonError::into_inner) = Arc::downgrade(application);
}

/// Says which customer the running work is for. An application with
/// customers that must not see each other gives one to its runtime.
#[doc(hidden)]
#[derive(Clone)]
pub struct Customer(pub fn() -> Option<String>);

/// The customer of the running work. What is remembered for later, such as a
/// result or an answer, is kept apart with it.
#[doc(hidden)]
pub fn customer() -> Option<String> {
    let find = application()?.get::<Customer>()?;
    (find.0)()
}

/// `None` in a program, or a test, without an application.
pub fn application() -> Option<Arc<AppRuntime>> {
    CURRENT.try_with(Arc::clone).ok().or_else(|| {
        LAST.read()
            .unwrap_or_else(PoisonError::into_inner)
            .upgrade()
    })
}
