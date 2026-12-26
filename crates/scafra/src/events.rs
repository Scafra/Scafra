//! Typed events inside the application.
//!
//! ```ignore
//! #[derive(Clone)]
//! pub struct OrderPlaced { pub id: OrderId }
//!
//! // In the same transaction: an error undoes the order too.
//! #[on_event]
//! async fn reserve(event: &OrderPlaced, stock: Arc<dyn Stock>) -> Result<(), DataError> { ... }
//!
//! // Only when the order was really saved.
//! #[on_event(after_commit)]
//! async fn count(event: &OrderPlaced, statistics: Arc<Statistics>) { ... }
//!
//! // After the commit too, while the caller goes on.
//! #[on_event(background)]
//! async fn send_mail(event: &OrderPlaced, mailer: Arc<dyn Mailer>) -> Result<(), MailError> { ... }
//!
//! #[transactional]
//! async fn place(&self, order: NewOrder) -> Result<Order, DataError> {
//!     let order = self.orders.insert(order.into()).await?;
//!     self.events.publish(OrderPlaced { id: order.id }).await?;
//!     Ok(order)
//! }
//! ```
//!
//! Listeners are found while compiling. Events are not saved: a process that
//! stops between the commit and a listener loses the event for that listener.

use std::{
    any::{Any, TypeId},
    sync::Arc,
};

use scafra_core::{BoxError, HookFuture};

use crate::{__private::GraphContext, extension::after_commit, Tasks};

/// When a listener runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// While the event is published, as part of the same transaction.
    Now,
    /// When the transaction has been committed. The caller waits for it.
    AfterCommit,
    /// When the transaction has been committed, as a background task.
    Background,
}

type AnyEvent = Arc<dyn Any + Send + Sync>;

/// A function with `#[on_event]`, made by generated code.
#[doc(hidden)]
#[derive(Clone)]
pub struct Listener {
    name: &'static str,
    phase: Phase,
    event: TypeId,
    run: Arc<dyn Fn(AnyEvent) -> HookFuture + Send + Sync>,
}

impl Listener {
    pub fn new<E, F>(name: &'static str, phase: Phase, run: F) -> Self
    where
        E: Send + Sync + 'static,
        F: Fn(Arc<E>) -> HookFuture + Send + Sync + 'static,
    {
        Self {
            name,
            phase,
            event: TypeId::of::<E>(),
            run: Arc::new(move |event| match event.downcast::<E>() {
                Ok(event) => run(event),
                Err(_) => Box::pin(async { Err("the event has another type".into()) }),
            }),
        }
    }
}

/// Publishes events to the functions with `#[on_event]`. Inject it as `Events`.
#[derive(Clone)]
pub struct Events {
    context: GraphContext,
    tasks: Tasks,
}

/// The events that were published in a test, also when their transaction was
/// undone afterwards.
///
/// ```ignore
/// let placed = app.shared::<KeptEvents>().published::<OrderPlaced>();
/// assert_eq!(placed.len(), 1);
/// ```
#[derive(Clone, Default)]
pub struct KeptEvents(Vec<AnyEvent>);

impl KeptEvents {
    /// Those of one type, the oldest first.
    pub fn published<E: Send + Sync + 'static>(&self) -> Vec<Arc<E>> {
        self.0
            .iter()
            .filter_map(|event| Arc::clone(event).downcast::<E>().ok())
            .collect()
    }
}

/// A listener that is part of the transaction failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum EventError {
    /// A listener returned an error.
    #[error("the listener `{listener}` failed: {source}")]
    Listener {
        /// The function.
        listener: &'static str,
        /// What it returned.
        source: BoxError,
    },
    /// Listeners can use every component, so they exist when all components do.
    #[error(
        "events can be published from `#[on_start]`, and not while components are constructed"
    )]
    NotStarted,
}

#[doc(hidden)]
pub async fn default_events(context: &GraphContext, tasks: Tasks) -> Events {
    if context.is_test() {
        context.runtime().change::<KeptEvents>(|_| {});
    }
    Events {
        context: context.clone(),
        tasks,
    }
}

impl Events {
    /// Runs the listeners for this type of event, by `order` and then by path.
    ///
    /// The first error of a listener in the transaction stops the others and is
    /// returned, so `?` rolls everything back. Errors of the other listeners are
    /// logged, because what they react to has already happened.
    pub async fn publish<E: Send + Sync + 'static>(&self, event: E) -> Result<(), EventError> {
        let listeners = self.context.listeners().ok_or(EventError::NotStarted)?;
        let event: AnyEvent = Arc::new(event);
        if self.context.is_test() {
            let kept = Arc::clone(&event);
            self.context
                .runtime()
                .change::<KeptEvents>(|events| events.0.push(kept));
        }
        for listener in listeners
            .iter()
            .filter(|listener| listener.event == TypeId::of::<E>())
        {
            let work = (listener.run)(Arc::clone(&event));
            let name = listener.name;
            match listener.phase {
                Phase::Now => work.await.map_err(|source| EventError::Listener {
                    listener: name,
                    source,
                })?,
                Phase::AfterCommit => {
                    after_commit(async move {
                        if let Err(error) = work.await {
                            tracing::error!(listener = name, %error, "an event listener failed");
                        }
                    })
                    .await;
                }
                Phase::Background => {
                    let tasks = self.tasks.clone();
                    after_commit(async move {
                        if !tasks.spawn(name, work) {
                            tracing::error!(
                                listener = name,
                                "an event was lost, because the application stops"
                            );
                        }
                    })
                    .await;
                }
            }
        }
        Ok(())
    }
}

#[cfg(feature = "data")]
impl From<EventError> for crate::DataError {
    fn from(error: EventError) -> Self {
        match error {
            EventError::Listener { listener, source } => match source.downcast::<Self>() {
                Ok(error) => *error,
                Err(source) => Self::Other(EventError::Listener { listener, source }.into()),
            },
            error => Self::Other(error.into()),
        }
    }
}

/// The answer that the listener chose, or 500.
#[cfg(feature = "web")]
impl From<EventError> for crate::AppError {
    fn from(error: EventError) -> Self {
        let EventError::Listener { listener, source } = error else {
            return Self::Internal(error.to_string());
        };
        let source = match source.downcast::<Self>() {
            Ok(error) => return *error,
            Err(source) => source,
        };
        #[cfg(feature = "data")]
        let source = match source.downcast::<crate::DataError>() {
            Ok(error) => return Self::from(*error),
            Err(source) => source,
        };
        Self::Internal(EventError::Listener { listener, source }.to_string())
    }
}
