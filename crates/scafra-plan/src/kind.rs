/// What kind of component a node is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum GraphNodeKind {
    /// A value from `#[provides]`.
    Bean,
    /// A struct with `#[service]`.
    Service,
    /// A struct with `#[component]`.
    Component,
    /// A trait with `#[repository]`.
    Repository,
    /// A struct with `#[controller]`.
    Controller,
    /// A route declared as a free function.
    Route,
    /// A function returning a raw Axum router.
    Router,
    /// Functions marked with `#[on_start]`, `#[on_ready]` and `#[on_shutdown]`.
    StartHook,
    /// A function with `#[on_ready]`.
    ReadyHook,
    /// A function with `#[on_shutdown]`.
    ShutdownHook,
    /// A function marked with `#[on_event]`.
    EventListener,
    /// A function that a component calls when there is work, such as
    /// `#[scheduled]`.
    Handler,
    /// A function marked with `#[seed]`.
    SeedHook,
    /// The injected arguments of a worker's `main` function.
    Main,
    /// A component that a `#[scafra::test]` function takes as an argument. It
    /// is only in the graph of a test.
    TestArgument,
}
