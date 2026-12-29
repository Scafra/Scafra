//! Scafra is a framework for web applications and services.
//!
//! What can be checked is checked when the program is built: a missing
//! component, two routes with the same address, a column that does not exist.
//!
//! ```ignore
//! use scafra::prelude::*;
//!
//! #[service]
//! pub struct Greeter {
//!     settings: Settings<GreetingSettings>,
//! }
//!
//! #[get("/hello/{name}")]
//! async fn hello(greeter: Arc<Greeter>, Path(name): Path<String>) -> String {
//!     format!("{}, {name}", greeter.settings.greeting)
//! }
//!
//! #[scafra::main]
//! async fn main() {}
//! ```
//!
//! Begin with `scafra new`, and read the guide in the repository from the top.
//! This is the reference: every type, function and attribute.
//!
//! # Find what you need
//!
//! | To do | Use |
//! |---|---|
//! | **Make components** | [`service`](macro@service), [`provides`](macro@provides), [`qualifier`](macro@qualifier), [`Lazy`] |
//! | **Read settings** | [`Config`](derive@Config), [`Settings`], [`LiveSettings`], [`Secret`] |
//! | **Answer requests** | [`get`](macro@get) and the others, [`controller`](macro@controller), [`web`] |
//! | **Check input** | [`Validate`](derive@Validate), [`Valid`] |
//! | **Answer errors** | [`Problem`](derive@Problem), [`AppError`] |
//! | **Limit and version routes** | [`limits`](macro@limits), [`version`](macro@version), [`etag`](macro@etag), [`idempotent`](macro@idempotent) |
//! | **Close routes** | [`roles`](macro@roles), [`scopes`](macro@scopes), [`authorize`](macro@authorize), [`CurrentUser`] |
//! | **Use a database** | [`Entity`](derive@Entity), [`repository`](macro@repository), [`transactional`](macro@transactional), [`data`] |
//! | **React to something** | [`on_event`](macro@on_event), [`Events`] |
//! | **Work later or by the clock** | [`job`](macro@job), [`scheduled`](macro@scheduled), [`Tasks`] |
//! | **Try again, or stop trying** | [`retry`](macro@retry), [`circuit_breaker`](macro@circuit_breaker), [`concurrency`](macro@concurrency) |
//! | **Measure** | [`timed`](macro@timed), [`counted`](macro@counted), [`Meter`] |
//! | **Run at the start and the stop** | [`on_start`](macro@on_start), [`on_ready`](macro@on_ready), [`on_shutdown`](macro@on_shutdown) |
//! | **Test** | [`test`](macro@test), [`TestApp`](test::TestApp) |
//! | **Write an extension** | [`Extension`](extension::Extension), [`module!`] |
//!
//! # Other crates
//!
//! `scafra add` puts them in a project.
//!
//! | Crate | What it adds |
//! |---|---|
//! | `scafra-views` | pages from templates, and forms |
//! | `scafra-session` | logins in a cookie |
//! | `scafra-security-oidc` | logins at Keycloak, Entra, Google and others |
//! | `scafra-security-ldap`, `scafra-security-saml` | logins with a company account |
//! | `scafra-admin` | pages for people who look after the data and the jobs |
//! | `scafra-flags` | switches that change while the application runs |
//! | `scafra-batch` | large runs that go on where they stopped |
//! | `scafra-keys` | API keys and passkeys |
//! | `scafra-mail`, `scafra-notifications` | mail, an inbox and webhooks |
//! | `scafra-channels` | messages to browsers while they look |
//! | `scafra-client` | calls to other HTTP services |
//! | `scafra-grpc` | gRPC |
//! | `scafra-messaging` | messages through Kafka, NATS or RabbitMQ |
//! | `scafra-cache`, `scafra-redis` | caches, and what several instances share |
//! | `scafra-storage` | files on a disk, S3, Azure and Google Cloud |
//! | `scafra-proxy` | stands in front of an old application |
//! | `scafra-config-vault`, `-aws`, `-azure`, `-google` | secrets from Vault, AWS, Azure and Google Cloud |
//! | `scafra-data-seaorm` | SeaORM in the same transactions |
//! | `scafra-mcp`, `scafra-ai` | tools for AI agents, and calls to language models |
//!
//! # Features
//!
//! | Feature | What it adds |
//! |---|---|
//! | `starter-api` | an API with PostgreSQL, security, OpenAPI and the actuator |
//! | `web`, `worker` | a web server, or a program without one |
//! | `postgres`, `mysql`, `sqlite` | a database |
//! | `security`, `accounts` | closed routes, and users with a password |
//! | `jobs` | work by the clock and in a queue |
//! | `openapi`, `actuator`, `devui` | the document, the operations and the pages for development |
//! | `telemetry` | traces, metrics and logs with OpenTelemetry |
//! | `tls` | HTTPS without a proxy |
//! | `test` | [`TestApp`](test::TestApp) |

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub use scafra_config as config;
pub use scafra_config::{
    config_section, BootUiConfig, Config, ConfigCapabilities, ConfigError, ConfigLoader,
    ConfigProperties, CorsConfig, ErrorFormat, LiveSettings, LoggingConfig, Properties,
    ScafraConfig, ServerConfig, Settings, ShutdownConfig, StartupConfig, ValidationError,
};
pub use scafra_core as core;
// The derives of Scafra write `::scafra`.
extern crate self as scafra;
pub use scafra_core::{
    Application, ApplicationContext, AsyncResource, AsyncResourceSet, Bean, BeanPostProcessor,
    ComponentKind, ComponentMetadata, GraphDescriptor, GraphEdgeDescriptor, GraphError,
    GraphNodeDescriptor, GraphNodeKind, GraphPhase, GraphPlan, Lazy, LazyError, ProviderFailure,
    Qualified, ScafraError,
};
pub use scafra_foundation as foundation;
pub use scafra_foundation::{
    startup, AppRuntime, AuthorizationMode, AuthorizationPolicy, BacktraceMode, FieldErrors,
    LogLevel, Secret, ShutdownPolicy, ShutdownReason,
};
// `Validate` and `Problem` are a trait or type and a derive macro in one name.
pub use scafra_foundation::Validate;
#[cfg(feature = "security")]
pub use scafra_macros::authorize;
#[doc(hidden)]
pub use scafra_macros::{__ScafraConditions, __scafra_compose};
pub use scafra_macros::{
    authenticated, bean, component, controller, delete, etag, get, head, idempotent, layer, limits,
    logger, main, migrations, module, on_event, on_ready, on_shutdown, on_start, options, patch,
    post, post_processor, provides, public, put, qualifier, repository, roles, router, routes,
    scopes, seed, service, test, transactional, version, Config, DbEnum, Entity, Id, Problem, Row,
    Schema, Validate,
};
#[cfg(feature = "worker")]
pub use scafra_macros::{circuit_breaker, concurrency, counted, fallback, retry, timed, Labels};
// Without the `jobs` feature these stop the build with a message that names
// the feature, instead of an attribute the compiler cannot find.
pub use scafra_macros::{job, scheduled};
pub use tracing::{debug, error, info, trace, warn};

#[cfg(feature = "actuator")]
pub use scafra_actuator as actuator;
#[cfg(feature = "actuator")]
pub use scafra_actuator::{
    register_health_check, ActuatorConfig, ActuatorSecurity, EndpointSelection, HealthConfig,
    HealthRegistry, HealthRegistryError,
};
#[cfg(feature = "bootui")]
pub use scafra_bootui as bootui;
#[cfg(feature = "scheduler")]
pub use scafra_scheduler::{
    register_scheduled_task, ScheduledTaskConfig, ScheduledTaskRegistration, Scheduler,
    SchedulerConfig, SchedulerConfigError, SchedulerError, SchedulerMetrics,
    SchedulerMetricsSnapshot, SchedulerShutdownHandle,
};
#[cfg(all(feature = "security", feature = "data"))]
mod audit;
#[cfg(feature = "security")]
pub mod security;
#[cfg(feature = "security")]
pub use scafra_security::{AccessDenied, Audit, AuditEvent, CurrentUser};
#[cfg(feature = "security")]
pub use scafra_security::{BasicAuthConfig, JwtConfig, SecurityConfig};
#[cfg(feature = "accounts")]
pub use scafra_security::{PasswordCheck, Passwords};
#[cfg(feature = "web")]
pub use scafra_web as web;
#[cfg(feature = "tls")]
pub use scafra_web::ClientCertificate;
#[cfg(feature = "web")]
pub use scafra_web::{
    asset, ClientIp, Connection, Created, Download, Json, LiveEvents, Multipart, NoContent, Path,
    Problem, Query, RequestScoped, Scoped, Socket, SocketError, Upload, Valid,
};
#[cfg(feature = "web")]
pub use scafra_web::{
    build_router, join_paths, run_on, run_on_with_log_level, serve_on, serve_on_with_policy,
    serve_on_with_shutdown, shutdown_channel, AppError, AuthenticationChallenge, ControllerPrefix,
    ControllerRegistration, ControllerRoutes, JsonBody, RouteAuthorizationMetadata, RouteMetadata,
    ServerError, ServerOutcome, ShutdownFuture, ShutdownHandle, ShutdownRequestError, WebError,
};
#[cfg(feature = "worker")]
pub mod clock;
#[cfg(feature = "worker")]
pub mod measure;
#[cfg(feature = "worker")]
pub use clock::Clock;
#[cfg(feature = "worker")]
pub use measure::Meter;
#[cfg(feature = "worker")]
pub use scafra_foundation::resilience;
#[cfg(feature = "jobs")]
pub mod jobs;
#[cfg(feature = "jobs")]
pub use jobs::Jobs;
#[cfg(all(feature = "jobs", feature = "data"))]
pub use queue::JobQueue;
#[cfg(feature = "devui")]
pub mod devui;
#[cfg(feature = "worker")]
pub mod events;
#[cfg(all(feature = "jobs", feature = "data"))]
pub mod queue;
#[cfg(feature = "telemetry")]
pub mod telemetry;
#[cfg(feature = "worker")]
pub use events::{EventError, Events, KeptEvents};
#[cfg(feature = "worker")]
pub use launch::arguments;
#[cfg(feature = "data")]
pub mod data;
#[cfg(feature = "data")]
mod tenants;
#[cfg(feature = "postgres")]
pub use scafra_data::PgPool;
#[cfg(feature = "data")]
pub use scafra_data::{ChildrenOf, Crud, DataError, Db, Entity, Factory, Page, Search, Slice, Tx};
#[cfg(feature = "actuator")]
pub use scafra_web::{
    build_router_with_actuator_and_health_registry, serve_on_with_actuator,
    serve_on_with_policy_and_actuator,
};
#[cfg(all(feature = "actuator", feature = "security"))]
pub use scafra_web::{
    build_router_with_actuator_and_health_registry_and_security,
    serve_on_with_policy_and_actuator_and_security,
    serve_on_with_policy_and_actuator_and_security_and_request_timeout_and_shutdown_callback,
    serve_router_on_with_policy_and_actuator_and_security_and_request_timeout_and_shutdown_callback,
};
/// What a route returns. Any error becomes an answer.
#[cfg(feature = "web")]
pub type Result<T, E = AppError> = std::result::Result<T, E>;

/// The result of functions in an application without a web server. `?` turns
/// every error into it.
#[cfg(not(feature = "web"))]
pub type Result<T, E = scafra_core::BoxError> = std::result::Result<T, E>;

mod context;
#[cfg(feature = "worker")]
pub mod tasks;
#[cfg(feature = "worker")]
pub use tasks::{Restart, Tasks};
#[cfg(all(feature = "worker", feature = "data"))]
mod commands;
#[cfg(all(feature = "data", any(debug_assertions, feature = "test")))]
mod dev_data;
#[cfg(feature = "worker")]
mod dev_reload;
#[cfg(feature = "worker")]
pub mod extension;
#[cfg(feature = "worker")]
mod launch;
mod program;
#[cfg(feature = "worker")]
mod reload;
#[cfg(feature = "worker")]
pub mod reports;
#[cfg(feature = "web")]
pub mod request;
#[cfg(feature = "worker")]
mod safety;
#[cfg(feature = "web")]
mod startup;
#[cfg(feature = "test")]
#[path = "testing.rs"]
pub mod test;
#[cfg(feature = "web")]
pub use startup::{
    overflow_options, router_options, run, run_with_finalized_resources, run_with_finalized_router,
    run_with_loader, run_with_loader_and_resources, run_with_resources, run_with_router,
};
#[doc(hidden)]
#[path = "private.rs"]
pub mod __private;
mod feature_macros;
pub mod prelude;

/// Why the application did not start.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum StartupError {
    /// The configuration is not valid.
    #[error(transparent)]
    Config(#[from] ConfigError),

    // Keep the payload for compatibility with callers that inspect the
    // variant, but never expose the configured value through Display. The
    // address may have come from an environment variable or secret-bearing
    // configuration source.
    /// The address of the server cannot be used.
    #[error("invalid configured server address")]
    Address(String),

    /// A function that runs at the start failed.
    #[error(transparent)]
    Core(#[from] scafra_core::ScafraError),

    /// A component could not be created.
    #[error(transparent)]
    Graph(#[from] scafra_core::GraphError),

    /// A lifecycle function returned an error. The log has the details.
    #[error("the lifecycle function `{name}` failed")]
    Hook {
        /// The name of the task.
        name: &'static str,
    },

    /// The application did not stop within the time.
    #[error("the application did not stop within the grace period")]
    ShutdownDeadline,

    /// A task that runs by the clock failed.
    #[cfg(feature = "scheduler")]
    #[error(transparent)]
    Scheduler(#[from] scafra_scheduler::SchedulerError),

    /// The server failed.
    #[cfg(feature = "web")]
    #[error(transparent)]
    Web(#[from] WebError),
}

impl StartupError {
    /// The entry that `scafra explain` shows.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Config(_) => "SCF0501",
            Self::Address(_) => "SCF0502",
            Self::Core(_) => "SCF0610",
            Self::Graph(_) => "SCF0608",
            Self::Hook { .. } => "SCF0606",
            Self::ShutdownDeadline => "SCF0607",
            #[cfg(feature = "scheduler")]
            Self::Scheduler(_) => "SCF0611",
            #[cfg(feature = "web")]
            Self::Web(WebError::Bind { .. }) => "SCF0601",
            #[cfg(feature = "web")]
            Self::Web(WebError::DuplicateRoute { .. }) => "SCF0120",
            #[cfg(feature = "web")]
            Self::Web(WebError::Tls(_)) => "SCF0612",
            #[cfg(feature = "web")]
            Self::Web(_) => "SCF0609",
        }
    }

    /// Returns the stable public category used by generated startup logs.
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::Config(_) => "configuration",
            Self::Address(_) => "address",
            Self::Core(_) => "lifecycle",
            Self::Graph(_) => "dependency_graph",
            Self::Hook { .. } => "lifecycle_function",
            Self::ShutdownDeadline => "shutdown_deadline",
            #[cfg(feature = "scheduler")]
            Self::Scheduler(_) => "scheduler",
            #[cfg(feature = "web")]
            Self::Web(_) => "web",
        }
    }
}

/// What the feature `mimalloc` is.
#[cfg(feature = "mimalloc")]
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;
