use std::{fmt, future::Future, pin::Pin, sync::Arc};

use scafra_foundation::{ShutdownPolicy, ShutdownReason};
use tokio::sync::OnceCell;

use crate::{AsyncResource, BoxError};

type Construct<T> =
    dyn Fn() -> Pin<Box<dyn Future<Output = Result<Arc<T>, BoxError>> + Send>> + Send + Sync;

/// A component that is constructed when it is first used.
///
/// Inject `Lazy<T>` in place of `Arc<T>`. Calls at the same time wait for one
/// construction. When it fails, the next call tries again.
///
/// ```ignore
/// #[service]
/// pub struct Reports { renderer: Lazy<PdfRenderer> }
///
/// let renderer = self.renderer.get().await?;
/// ```
pub struct Lazy<T>(Arc<Inner<T>>);

struct Inner<T> {
    name: &'static str,
    value: OnceCell<Arc<T>>,
    construct: Box<Construct<T>>,
}

/// The component behind a [`Lazy`] could not be constructed.
#[derive(Debug, thiserror::Error)]
#[error("the component from `{provider}` could not be created")]
pub struct LazyError {
    /// The provider that failed.
    pub provider: &'static str,
    #[source]
    source: BoxError,
}

impl<T> Clone for Lazy<T> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<T> fmt::Debug for Lazy<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Lazy")
            .field("provider", &self.0.name)
            .field("created", &self.0.value.initialized())
            .finish()
    }
}

impl<T: Send + Sync + 'static> Lazy<T> {
    #[doc(hidden)]
    pub fn new<C, F>(name: &'static str, construct: C) -> Self
    where
        C: Fn() -> F + Send + Sync + 'static,
        F: Future<Output = Result<Arc<T>, BoxError>> + Send + 'static,
    {
        Self(Arc::new(Inner {
            name,
            value: OnceCell::new(),
            construct: Box::new(move || Box::pin(construct())),
        }))
    }

    /// A value that already exists, normally in a test.
    pub fn ready(value: Arc<T>) -> Self {
        Self(Arc::new(Inner {
            name: "Lazy::ready",
            value: OnceCell::new_with(Some(value)),
            construct: Box::new(|| {
                Box::pin(async { Err(BoxError::from("the value already exists")) })
            }),
        }))
    }

    /// The component, constructed by the first call.
    pub async fn get(&self) -> Result<Arc<T>, LazyError> {
        self.0
            .value
            .get_or_try_init(|| (self.0.construct)())
            .await
            .cloned()
            .map_err(|source| LazyError {
                provider: self.0.name,
                source,
            })
    }

    /// The component when it has been used.
    pub fn created(&self) -> Option<&Arc<T>> {
        self.0.value.get()
    }
}

/// Closes the component when it was constructed.
impl<T: AsyncResource> AsyncResource for Lazy<T> {
    type ShutdownError = T::ShutdownError;

    fn request_shutdown(&self, reason: ShutdownReason) {
        if let Some(resource) = self.created() {
            resource.request_shutdown(reason);
        }
    }

    async fn shutdown(
        &self,
        reason: ShutdownReason,
        policy: ShutdownPolicy,
    ) -> Result<(), Self::ShutdownError> {
        match self.created() {
            Some(resource) => resource.shutdown(reason, policy).await,
            None => Ok(()),
        }
    }
}
