//! What a request knows, for work that goes on after its route has returned.

use std::{future::Future, pin::Pin};

/// Runs `work` as if it were part of the request that is running now, wherever
/// it is awaited: the user, the customer and the token of the caller stay the
/// same. Use it for the parts of an answer that are made while they are sent,
/// and for tasks that you start with `tokio::spawn`.
///
/// ```ignore
/// live.run(|sender| scafra::request::carried(async move {
///     // `#[authorize(...)]` works as in the route.
///     reports.write_to(sender).await
/// }))
/// ```
///
/// Work without a request stays without one.
pub fn carried<'a, F>(work: F) -> Pin<Box<dyn Future<Output = F::Output> + Send + 'a>>
where
    F: Future + Send + 'a,
    F::Output: Send,
{
    let work: Pin<Box<dyn Future<Output = F::Output> + Send + 'a>> = Box::pin(work);
    let token = scafra_foundation::caller::token();
    let work = Box::pin(scafra_foundation::caller::with_token(token, work));
    #[cfg(feature = "data")]
    let work: Pin<Box<dyn Future<Output = F::Output> + Send + 'a>> =
        match scafra_data::Tenant::current() {
            Some(tenant) => Box::pin(tenant.scope(work)),
            None => work,
        };
    #[cfg(feature = "security")]
    let work: Pin<Box<dyn Future<Output = F::Output> + Send + 'a>> =
        match crate::CurrentUser::current() {
            Some(user) => Box::pin(user.run(work)),
            None => work,
        };
    match scafra_foundation::current::application() {
        Some(application) => Box::pin(scafra_foundation::current::within(application, work)),
        None => work,
    }
}
