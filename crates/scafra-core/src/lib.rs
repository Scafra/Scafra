//! Framework-neutral application primitives used by Scafra adapters.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod errors;
mod explanation;
mod graph;
mod lazy;
mod lifecycle;
mod registration;

pub use errors::{
    GraphError, GraphPhase, LifecycleError, LifecycleFailure, ProviderFailure, ScafraError,
};
pub use explanation::{
    ComponentExplanation, ConditionExplanation, DependencyExplanation, GraphExplanation,
    ModuleExplanation,
};
pub use graph::{
    GraphDescriptor, GraphEdgeDescriptor, GraphNodeDescriptor, GraphNodeKind, GraphPlan,
};
pub use lazy::{Lazy, LazyError};
pub use lifecycle::{
    Application, ApplicationContext, LifecycleHook, LifecyclePhase, LifecycleState,
};
pub use registration::__private;
pub use registration::{
    AsyncResource, AsyncResourceSet, Bean, BeanPostProcessor, BoxError, ComponentKind,
    ComponentMetadata, ComponentRegistration, HookFuture, LifecycleHooks,
    OptionalExtensionRegistration, PostProcessorRegistration, Qualified, Replace, Service,
};

#[cfg(test)]
mod tests;
