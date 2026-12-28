//! Capability-aware convenient imports.
#[cfg(feature = "test")]
pub use crate::test::TestApp;
#[cfg(feature = "web")]
pub use crate::web::axum::{
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
#[cfg(feature = "tls")]
pub use crate::ClientCertificate;
#[cfg(all(feature = "jobs", feature = "data"))]
pub use crate::JobQueue;
#[cfg(feature = "jobs")]
pub use crate::Jobs;
#[cfg(feature = "web")]
pub use crate::{
    asset, authenticated, build_router, controller, delete, etag, get, head, idempotent, layer,
    limits, main, options, patch, post, public, put, roles, router, routes, run_with_loader,
    run_with_loader_and_resources, scopes, version, AppError, AuthenticationChallenge, ClientIp,
    Connection, ControllerPrefix, ControllerRegistration, ControllerRoutes, Created, Download,
    Json, JsonBody, LiveEvents, Multipart, NoContent, Path, Problem, Query, RouteMetadata, Schema,
    Scoped, ServerError, ServerOutcome, Socket, SocketError, Upload, Valid, WebError,
};
#[cfg(feature = "security")]
pub use crate::{authorize, AccessDenied, Audit, AuditEvent, CurrentUser};
pub use crate::{
    bean, component, debug, error, info, logger, on_event, on_ready, on_shutdown, on_start,
    post_processor, provides, qualifier, repository, seed, service, startup, trace, warn,
    Application, ApplicationContext, AsyncResource, AsyncResourceSet, AuthorizationMode,
    AuthorizationPolicy, BacktraceMode, Bean, BeanPostProcessor, BootUiConfig, ComponentKind,
    ComponentMetadata, Config, ConfigCapabilities, ConfigError, ConfigLoader, ConfigProperties,
    GraphDescriptor, GraphEdgeDescriptor, GraphError, GraphNodeDescriptor, GraphNodeKind,
    GraphPhase, GraphPlan, Lazy, LiveSettings, LogLevel, LoggingConfig, Properties,
    ProviderFailure, Result, ScafraConfig, ScafraError, Secret, ServerConfig, Settings,
    ShutdownConfig, ShutdownPolicy, ShutdownReason, StartupConfig, StartupError, Validate,
    ValidationError,
};
#[cfg(feature = "worker")]
pub use crate::{
    circuit_breaker, concurrency, counted, fallback, retry, timed, Clock, EventError, Events,
    Labels, Meter, Restart, Tasks,
};
// Without `jobs` the attributes explain which feature they need.
pub use crate::{job, scheduled};
#[cfg(feature = "actuator")]
pub use crate::{register_health_check, ActuatorConfig, HealthRegistry, HealthRegistryError};
#[cfg(feature = "scheduler")]
pub use crate::{
    register_scheduled_task, ScheduledTaskConfig, ScheduledTaskRegistration, Scheduler,
    SchedulerConfig, SchedulerConfigError, SchedulerError, SchedulerMetrics,
    SchedulerMetricsSnapshot, SchedulerShutdownHandle,
};
#[cfg(feature = "data")]
pub use crate::{
    transactional, ChildrenOf, Crud, DataError, Db, DbEnum, Entity, Factory, Id, Page, Row, Search,
    Slice, Tx,
};
#[cfg(feature = "accounts")]
pub use crate::{PasswordCheck, Passwords};
pub use std::sync::Arc;
