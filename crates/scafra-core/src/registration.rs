use scafra_foundation::{Phase, PhaseMetadata, ShutdownPolicy, ShutdownReason};
use std::future::Future;

use crate::GraphError;

/// What a registered component is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ComponentKind {
    /// A value that a function makes.
    Bean,
    /// Settings.
    Configuration,
    /// A service.
    Service,
    /// A controller.
    Controller,
}

/// Small, static metadata record for a framework component.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentMetadata {
    /// The name of the type.
    pub name: &'static str,
    /// What it is.
    pub kind: ComponentKind,
}

/// Link-time component metadata emitted by component macros.
pub struct ComponentRegistration {
    /// The name of the type.
    pub name: &'static str,
    /// What it is.
    pub kind: ComponentKind,
}

/// A framework extension that is linked into the application explicitly.
pub struct OptionalExtensionRegistration {
    /// The name of the extension.
    pub name: &'static str,
    /// Starts it.
    pub start: fn(),
}

inventory::collect!(OptionalExtensionRegistration);

inventory::collect!(ComponentRegistration);

/// A typed extension point invoked around component initialization.
pub trait BeanPostProcessor: Send + Sync + 'static {
    /// Runs when a component is made, before others get it.
    fn before_initialization(
        &self,
        _bean_name: &str,
        _metadata: &ComponentMetadata,
    ) -> Result<(), String> {
        Ok(())
    }

    /// Runs after that, for every component.
    fn after_initialization(
        &self,
        _bean_name: &str,
        _metadata: &ComponentMetadata,
    ) -> Result<(), String> {
        Ok(())
    }
}

/// Static registration record emitted by `#[post_processor]`.
pub struct PostProcessorRegistration {
    /// The name in messages.
    pub name: &'static str,
    /// Makes the post processor.
    pub create: fn() -> Box<dyn BeanPostProcessor>,
}

impl PostProcessorRegistration {
    /// Derives the stable startup metadata for this compatibility-preserving
    /// registration shape.
    pub const fn metadata(&self) -> PhaseMetadata {
        PhaseMetadata::new(Phase::Startup, self.name, 0, "inventory::post_processor")
    }
}

inventory::collect!(PostProcessorRegistration);

/// Optional marker trait for application-defined bean values.
///
/// Typed graph composition does not require this marker. The `#[bean]` macro
/// intentionally does not implement it: a macro cannot reliably distinguish a
/// local type from a foreign type imported under a local name, and Rust's
/// orphan rules forbid implementing Scafra's trait for a foreign type.
/// Applications that use `Bean` as their own bound can implement it for local
/// types.
pub trait Bean: Send + Sync + 'static {}

/// A resource created by an asynchronous graph provider.
///
/// Applications implement this trait on an application-owned type, usually a
/// newtype around a third-party client or pool. `shutdown` must cooperatively
/// stop work owned by the resource and return after that work has drained.
/// The supplied policy lets the implementation apply its grace period. The
/// framework does not forcibly cancel arbitrary provider or cleanup futures.
pub trait AsyncResource: Send + Sync + 'static {
    /// The typed error returned when resource teardown fails.
    type ShutdownError: std::error::Error + Send + Sync + 'static;

    /// Prevents the resource from accepting new owned work when shutdown
    /// begins. Implementations should make this operation prompt and
    /// idempotent; the default is suitable for resources without task loops.
    fn request_shutdown(&self, _reason: ShutdownReason) {}

    /// Requests cooperative shutdown and waits for owned work to finish.
    fn shutdown<'a>(
        &'a self,
        reason: ShutdownReason,
        policy: ShutdownPolicy,
    ) -> impl Future<Output = Result<(), Self::ShutdownError>> + Send + 'a;
}

/// The generated, statically typed set of resources retained for an
/// application's lifetime.
///
/// Implementations shut resources down in reverse dependency order and keep
/// attempting cleanup after an individual failure.
pub trait AsyncResourceSet: Send + Sync + 'static {
    /// Starts cooperative shutdown for every owned resource. The generated
    /// implementation calls resources in reverse dependency order.
    fn request_shutdown(&self, _reason: ShutdownReason) {}

    /// Shuts down all resources owned by this set.
    fn shutdown<'a>(
        &'a self,
        reason: ShutdownReason,
        policy: ShutdownPolicy,
    ) -> impl Future<Output = Result<(), GraphError>> + Send + 'a;
}

impl AsyncResourceSet for () {
    async fn shutdown(
        &self,
        _reason: ShutdownReason,
        _policy: ShutdownPolicy,
    ) -> Result<(), GraphError> {
        Ok(())
    }
}

#[doc(hidden)]
pub mod __private {
    pub use inventory;

    use std::task::Poll;

    use super::{BoxError, HookFuture};

    /// Moves a value out of the generated graph. The graph is linked at compile
    /// time, so a live consumer always has a constructed dependency.
    pub fn taken<T>(slot: &mut Option<T>) -> T {
        slot.take()
            .expect("the generated graph constructs every live dependency once")
    }

    /// Borrows a value that several consumers share.
    pub fn live<T>(slot: &Option<T>) -> &T {
        slot.as_ref()
            .expect("the generated graph constructs every live dependency once")
    }

    /// Shuts one resource down and records its failure.
    ///
    /// The generated graph calls this instead of matching on the result of
    /// `AsyncResource::shutdown` itself: rust-analyzer 1.101 cannot infer the
    /// error of an `async fn` that implements the trait's `impl Future`, and
    /// marks every application with a resource as wrong. Here the error is the
    /// associated type of a generic parameter, which it does follow.
    pub async fn shut_down<T: super::AsyncResource>(
        resource: &T,
        provider: &'static str,
        source: &'static str,
        reason: scafra_foundation::ShutdownReason,
        policy: scafra_foundation::ShutdownPolicy,
    ) -> Option<crate::ProviderFailure> {
        resource
            .shutdown(reason, policy)
            .await
            .err()
            .map(|error| crate::ProviderFailure::cleanup_failure(provider, source, error))
    }

    /// The configuration did not select one provider.
    #[derive(Debug, thiserror::Error)]
    #[error("{0}")]
    pub struct ChoiceError(String);

    /// `choices` holds the provider, its condition and whether it is met.
    pub fn check_choice(
        wanted: &str,
        choices: &[(&str, &str, bool)],
        optional: bool,
    ) -> Result<(), ChoiceError> {
        let list = |wanted: bool| {
            choices
                .iter()
                .filter(|(_, _, met)| *met == wanted)
                .map(|(provider, condition, _)| format!("`{provider}` when `{condition}`"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        match choices.iter().filter(|(_, _, met)| *met).count() {
            0 if optional => Ok(()),
            1 => Ok(()),
            0 => Err(ChoiceError(format!(
                "the configuration selects no `{wanted}`; the choices are {}",
                list(false)
            ))),
            _ => Err(ChoiceError(format!(
                "the configuration selects more than one `{wanted}`: {}",
                list(true)
            ))),
        }
    }

    /// Runs two futures at the same time, in one task.
    pub async fn join<A: std::future::Future, B: std::future::Future>(
        first: A,
        second: B,
    ) -> (A::Output, B::Output) {
        let mut first = std::pin::pin!(first);
        let mut second = std::pin::pin!(second);
        let (mut left, mut right) = (None, None);
        std::future::poll_fn(move |context| {
            if left.is_none() {
                if let Poll::Ready(value) = first.as_mut().poll(context) {
                    left = Some(value);
                }
            }
            if right.is_none() {
                if let Poll::Ready(value) = second.as_mut().poll(context) {
                    right = Some(value);
                }
            }
            match (left.take(), right.take()) {
                (Some(first), Some(second)) => Poll::Ready((first, second)),
                (first, second) => {
                    left = first;
                    right = second;
                    Poll::Pending
                }
            }
        })
        .await
    }

    /// Accepted return types of lifecycle functions.
    pub trait HookOutput {
        fn into_hook_result(self) -> Result<(), BoxError>;
    }

    impl HookOutput for () {
        fn into_hook_result(self) -> Result<(), BoxError> {
            Ok(())
        }
    }

    impl<E: Into<BoxError>> HookOutput for Result<(), E> {
        fn into_hook_result(self) -> Result<(), BoxError> {
            self.map_err(Into::into)
        }
    }

    pub fn boxed_hook<F>(future: F) -> HookFuture
    where
        F: std::future::Future<Output = Result<(), BoxError>> + Send + 'static,
    {
        Box::pin(future)
    }
}

/// Any error that can be sent to another thread.
pub type BoxError = Box<dyn std::error::Error + Send + Sync>;
/// What a function with `#[on_start]` or the like does.
pub type HookFuture = std::pin::Pin<Box<dyn Future<Output = Result<(), BoxError>> + Send>>;

/// Application functions that run at fixed points of the lifecycle.
///
/// `start` runs after every component is constructed and before the listener is
/// bound. `ready` runs when the application accepts requests. `shutdown` runs
/// after the last request and before resources are closed. Each list runs one
/// function at a time, by `order` and then by path.
#[derive(Default)]
pub struct LifecycleHooks {
    /// Runs before the application takes work.
    pub start: Vec<(&'static str, HookFuture)>,
    /// Runs when the application takes work.
    pub ready: Vec<(&'static str, HookFuture)>,
    /// Runs when the application stops.
    pub shutdown: Vec<(&'static str, HookFuture)>,
    /// Functions that fill the database with data. They only run when that is
    /// asked for.
    pub seed: Vec<(&'static str, HookFuture)>,
}

/// Replaces one provider in a generated graph, normally in a test.
///
/// The generated `Overrides` type implements this for every type in the graph,
/// so replacing something the application does not use fails to compile.
#[diagnostic::on_unimplemented(
    message = "the application graph has no component of type `{T}`",
    label = "nothing to replace with this type",
    note = "return `Arc<dyn Trait>` to replace a component that is injected as a trait"
)]
pub trait Replace<T> {
    /// Uses this value and not the one of the application.
    fn replace(&mut self, value: T);
}

/// A replacement for a provider with `#[qualifier(Q)]`.
pub struct Qualified<Q, T> {
    value: T,
    marker: std::marker::PhantomData<fn() -> Q>,
}

impl<Q, T> Qualified<Q, T> {
    /// Marks a value with its qualifier.
    pub fn new(value: T) -> Self {
        Self {
            value,
            marker: std::marker::PhantomData,
        }
    }

    /// The value without its qualifier.
    pub fn into_inner(self) -> T {
        self.value
    }
}

/// Marker trait implemented by `#[service]` components.
pub trait Service: Send + Sync + 'static {}
