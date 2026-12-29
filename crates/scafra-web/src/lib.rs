//! Axum/Tokio integration for Scafra.
//!
//! The default feature selection provides plain HTTP, JSON, tracing, request
//! limits, and graceful shutdown. `security` adds Basic/shared-bearer security,
//! `jwt` adds local JWT validation, `jwks` adds remote key retrieval, and
//! `actuator` adds operational endpoints. `standard` selects all integrations.
//!
//! Use [`RouterOptions`] to compose only the integrations compiled into the
//! application. Authorization declarations always remain available: router
//! construction rejects protected routes when security is absent or disabled.
//! Generated route-local guards preserve protection through Axum composition.
//! [`finish_managed_router`] explicitly composes them with a shared context;
//! handwritten routes need [`guard_axum_router`] before merging. Legacy finish
//! and raw serving APIs retain application-wide enforcement for arbitrary routes.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod assets;
mod client;
mod compression;
mod conditional;
mod connection;
#[cfg(feature = "openapi")]
mod docs;
mod errors;
mod extract;
mod files;
#[doc(hidden)]
pub mod grpc;
#[cfg(feature = "http3")]
mod http3;
mod idempotent;
mod json;
mod limits;
mod live;
mod observe;
mod problem;
mod rate;
mod registration;
mod routing;
mod scope;
mod server;
mod stack;
#[cfg(feature = "tls")]
pub mod tls;
mod versioning;

pub use axum;
#[cfg(feature = "actuator")]
pub use scafra_actuator;
pub use scafra_core;
#[cfg(feature = "openapi")]
pub use scafra_openapi as openapi;
pub use tower;
pub use tower_http;

/// Internal re-exports used by generated code. They are public only so a
/// downstream application does not need to depend on Scafra's implementation
/// crates directly.
#[doc(hidden)]
pub mod __private {
    pub use crate::routing::register_default_controllers_with_options;
    pub use crate::routing::{authorize_route, route_guard};
    pub use crate::versioning::{versioned, versioned_length};
    pub use inventory;
}
#[doc(hidden)]
pub use extract::written;

pub use assets::{asset, content_type, AssetDirectory};
#[cfg(feature = "tls")]
pub use client::ClientCertificate;
pub use client::{ClientIp, Network};
pub use conditional::{Conditional, ConditionalAnswer, ETag, IfMatch};
pub use connection::{ConnectionOptions, OverflowOptions};
#[cfg(feature = "openapi")]
pub use docs::{describe_routes, describe_versions, Documentation};
pub use errors::{AppError, AuthenticationChallenge, ServerError, WebError};
pub use extract::{Created, Json, NoContent, Path, Query, Valid, ValidSource};
pub use files::{Download, Multipart, Part, Pieces, Upload, UploadError};
pub use idempotent::{
    IdempotencyStore, Idempotent, IdempotentAnswer, KeptAnswer, Known, IDEMPOTENCY_KEY, REPLAYED,
};
pub use json::JsonBody;
pub use limits::with_request_body_limit;
pub use live::{AnyEvent, Connection, Event, LiveEvents, Message, Sender, Socket, SocketError};
pub use problem::Problem;
pub use rate::{RateAnswer, RateCall, RateLimit, RateLimited, RateStore};
pub use registration::{ControllerPrefix, ControllerRegistration, ControllerRoutes, RouteMetadata};
#[doc(hidden)]
pub use registration::{RouteLimits, VersionedRoute};
#[doc(hidden)]
pub use routing::describe_access;
#[cfg(feature = "actuator")]
#[doc(hidden)]
pub use routing::separate_operational_router;
pub use routing::{
    build_router, build_router_with_options, default_controller_metadata, finish_managed_router,
    finish_router_with_options, guard_axum_router, join_paths, managed_operational_router,
    merge_axum_router, operational_router, register_default_controllers,
    validate_routes_with_options, with_request_timeout, FinalizedRouter, RouterOptions,
};
#[cfg(feature = "actuator")]
pub use routing::{
    build_router_with_actuator, build_router_with_actuator_and_health_registry, validate_routes,
};
#[cfg(all(feature = "actuator", feature = "security"))]
pub use routing::{
    build_router_with_actuator_and_health_registry_and_security,
    build_router_with_actuator_and_security, finish_router,
};
pub use routing::{Fallback, OuterLayers};
#[cfg(feature = "actuator")]
pub use scafra_actuator::register_health_check;
#[cfg(feature = "actuator")]
pub use scafra_actuator::{
    ActuatorConfig, ActuatorSecurity, EndpointSelection, HealthCheckFuture,
    HealthCheckRegistration, HealthConfig, HealthRegistry, HealthRegistryError,
};
pub use scafra_foundation::{
    AuthorizationMode, AuthorizationPolicy, ControllerAuthorizationRegistration,
    RouteAuthorizationMetadata,
};
#[cfg(feature = "jwt")]
pub use scafra_security::JwtConfig;
#[cfg(feature = "test")]
pub use scafra_security::TestUser;
#[cfg(feature = "security")]
pub use scafra_security::{BasicAuthConfig, CurrentUser, SecurityConfig};
#[doc(hidden)]
pub use scope::{scope_factory, RequestScopes, ScopeFactory};
pub use scope::{RequestScoped, Scoped};
pub use server::{
    listen_with_backlog, serve_application, serve_application_with_admission, shutdown_signal,
};
pub use server::{
    run, run_on, run_on_with_log_level, serve_application_router_with_options_and_callbacks,
    serve_finalized_listener_with_shutdown, serve_finalized_router_with_callbacks, serve_on,
    serve_on_with_policy, serve_on_with_shutdown, serve_router_with_options_and_callbacks,
    shutdown_channel, ApplicationRouter, ServerOutcome, ShutdownFuture, ShutdownHandle,
    ShutdownRequestError,
};
#[cfg(all(feature = "actuator", feature = "security"))]
pub use server::{
    serve_on_with_policy_and_actuator_and_security,
    serve_on_with_policy_and_actuator_and_security_and_request_timeout,
    serve_on_with_policy_and_actuator_and_security_and_request_timeout_and_callbacks,
    serve_on_with_policy_and_actuator_and_security_and_request_timeout_and_shutdown_callback,
    serve_router_on_with_policy_and_actuator_and_security_and_request_timeout,
    serve_router_on_with_policy_and_actuator_and_security_and_request_timeout_and_callbacks,
    serve_router_on_with_policy_and_actuator_and_security_and_request_timeout_and_shutdown_callback,
};
pub use versioning::{Deprecation, VersionStrategy, Versioning};

#[cfg(test)]
mod tests;

#[cfg(feature = "actuator")]
pub use server::{serve_on_with_actuator, serve_on_with_policy_and_actuator};
