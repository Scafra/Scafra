# Application reference

Details about the CLI, project layout, logging and configuration. This text was
written for 0.1 and applies to 2.0 unless [the upgrade guide](upgrading.md) or
[the guide](guide.md) says otherwise.

## Create an application

From this checkout, create a starter with `scafra new`:

~~~bash
cargo run -p scafra-cli -- new storefront
cargo run -p scafra-cli -- new billing-api --kind api
cargo run -p scafra-cli -- new catalog --kind service
cargo run -p scafra-cli -- new admin --kind web
cargo run -p scafra-cli -- new backoffice --kind monolith
~~~

Omitting `--kind` defaults to `web`. The canonical values are `web`, `api`,
`service`, and `monolith`; `microservice` is accepted as an alias for
`service`.

| Kind | Representative route | Sample response |
| --- | --- | --- |
| `web` | `GET /hello/Alice` | `Hello, Alice!` |
| `api` | `GET /api/greetings/Alice` | JSON `{"message":"Hello, Alice!"}` |
| `service` | `GET /health` | `ok` |
| `monolith` | `GET /catalog/items` | JSON catalog items |

The API response is `application/json` with body
`{"message":"Hello, Alice!"}`. The monolith response is also
`application/json`, with the sample body
`[{"id":1,"name":"Notebook"},{"id":2,"name":"Pen"}]`.

Run a generated project with the standard Rust toolchain:

~~~bash
cd billing-api
cargo check
cargo run
~~~

In another terminal:

~~~bash
curl http://127.0.0.1:8080/api/greetings/Alice
~~~

Scafra supports Spring Boot Actuator-style operational endpoints. They are
opt-in and can be selected individually or all at once:

They can be disabled in `application.yaml`:

~~~yaml
actuator:
  endpoints: [health, live, ready, info]
  security:
    enabled: false
  health:
    checks: [database]
~~~

Use `endpoints: "*"` for all endpoints, or
`actuator.endpoints=health,info` in `application.properties`.

Metrics can be exposed with `metrics`, and actuator endpoints can be protected
with `actuator.security.enabled=true` and a bearer token. For application
dependencies, build a `HealthRegistry` for each graph and move it into the
actuator router before serving requests:

~~~rust,ignore
let store = std::sync::Arc::new(PetStore::new());
let store_for_check = std::sync::Arc::clone(&store);
let mut health = scafra::HealthRegistry::new();
health.register("pet-store", move || {
    let store = std::sync::Arc::clone(&store_for_check);
    async move { store.ping().await.is_ok() }
})?;

let router = scafra::actuator::router_with_health_registry(
    &config.actuator,
    health,
)?;
~~~

The closure owns the service handle for this application. Build separate
registries for separate graphs, even when their checks share a name. The
registry is consumed by router construction and stays fixed for the router's
lifetime; register checks before serving starts. Registration rejects empty or
whitespace-only names and duplicate names within one registry.

Generated dependency graphs also expose
`Graph::build_router_with_health_registry`. Use it from a custom
`run_with_router` startup path when the registry captures graph-owned service
handles. `compose_with` can receive an application-owned `Arc` while a clone is
captured by a health check. The standard `#[scafra::main]` path keeps using the
legacy static registration path for compatibility; graph-scoped registration
is explicit and is not discovered automatically from service types.

`register_health_check!` remains available for simple checks that only inspect
process-wide state. Its inventory registrations are process-global, run for
every router built with a compatibility constructor such as
`router(&ActuatorConfig)` or `build_router_with_actuator`, and cannot access a
particular graph's services. Existing users can migrate by creating a
`HealthRegistry`, registering closures that capture their service handles, and
using `router_with_health_registry` or the generated graph method.

An empty `actuator.health.checks` list selects all checks in that router's
registry; `*` also selects all checks. An empty registry has no dependency
checks and reports `UP`. A configured unknown name is rejected during
graph-scoped router construction. Scafra's standard web builder and generated
application graph also validate legacy `register_health_check!` names before
serving. Call `scafra::actuator::try_router` when building a legacy router
directly. The source-compatible `router` constructor cannot return a
construction error, so it reports `DOWN` for an unknown selection. Startup
diagnostics identify `actuator.health.checks` and list the unknown
identifiers, without including actuator credentials. With `*`, any additional
configured names are still validated and must exist. Repeated configured names
are treated as a selection set and do not run a check more than once; duplicate
registry names are rejected. Duplicate process-wide
`register_health_check!` names are also rejected by fallible startup
validation; the compatibility `router` fails closed for such a registry.

The check-name validation uses the effective `ScafraConfig` passed to router
construction, after base configuration, the selected profile, and environment
overrides have been merged. Generated applications validate after graph
providers initialize and before the server binds; if this fails, their
application-owned async resources follow the normal startup cleanup path.

Checks may perform asynchronous I/O and return `false` when a dependency is
unhealthy. They must not block synchronously while being polled. Each selected
check runs sequentially with a 1000 ms timeout by default; set
`actuator.health.check_timeout_ms` to change the per-check timeout. A check that
returns `false`, unwinds while being created or polled, or times out marks
readiness and aggregate health `DOWN` (HTTP 503). Panic payloads are not included
in actuator responses or Scafra's health-check log messages. With `panic=abort`,
a panic terminates the process. A timeout drops the async future, but work
detached by that future and external side effects cannot be cancelled or
undone. A cancelled probe request also drops its in-flight check future.

To migrate a synchronous check, make it an `async fn` and use asynchronous I/O;
there is no safe way to interrupt an arbitrary blocking Rust function after it
starts. If code constructs `HealthConfig` with a struct literal, add
`..HealthConfig::default()` or set `check_timeout_ms` explicitly.

The readiness aliases `/ready`, `/health/ready`, and
`/actuator/health/readiness` evaluate the configured checks; a selected check
that fails returns `DOWN` with HTTP 503. The liveness aliases `/live`,
`/health/live`, and `/actuator/health/liveness` return `UP` without running
dependency checks, so a dependency failure does not make the process appear
dead. Aggregate health at `/health` and `/actuator/health` uses the same selected
checks as readiness. Actuator authorization is checked before any protected
health check executes. Multiple application graphs in one process are
supported when each uses its own `HealthRegistry`; legacy static checks remain
shared by design.

Scafra's application security is opt-in. It supports a shared bearer token,
HTTP Basic authentication, or JWT resource-server validation. JWT can use a
local HS256 secret for development, or discover RSA signing keys from an OIDC
issuer:

~~~yaml
security:
  enabled: true
  hide_unauthorized: false
  jwt:
    enabled: true
    issuer_uri: https://issuer.example.com
    audiences: [scafra-api]
    required_scopes: [api.read]
~~~

For local development, replace `issuer_uri` with a development-only
`secret`. A direct `jwk_set_uri` can be used when issuer discovery is not
available; production secrets should be supplied through Scafra's environment
configuration. See the [HTTP security guide](security.md) for controller
and route policies, credential claim formats, `401`/`403` behavior, and
migration details.

Application logging is available directly from the prelude. Scafra re-exports
structured `tracing` macros, so services do not need to call the foundation
module explicitly:

~~~rust
use scafra::prelude::*;

#[service]
struct OrderService;

#[logger]
impl OrderService {
    fn create(&self) {
        info!(operation = "create", "creating order");
        warn!("order has no customer");
    }
}
~~~

`#[logger]` can also be placed on a function. It creates a structured span
with the service type and function name; arguments and `self` are excluded by
default so logging does not accidentally require `Debug` or expose values.

Select the facade `bootui` feature to use this configuration. BootUI is disabled
and local-only by default. `bootui.host` must be an IPv4 or IPv6 address
literal; the default is the IPv4 loopback address:

~~~yaml
bootui:
  enabled: true
  host: 127.0.0.1
  port: 8091
  path: /bootui
  local_only: true
~~~

The dashboard is added explicitly by the application:

~~~rust
let router = scafra_bootui::layer(router, &config.bootui);
~~~

`scafra_bootui::layer(router, &config.bootui)` remains available for existing
applications. It loads the rest of the application configuration once when
the router is composed. The checked `try_layer_with_config` API is preferred
when configuration comes from a custom source because it returns policy errors
to the caller. If that compatibility wrapper cannot load application settings,
it logs a safe warning and leaves dashboard routes uninstalled; use the checked API
to handle that error explicitly.

BootUI's `/api/config` response is an allow-listed dashboard snapshot containing
only the server host/port and active profile, which the dashboard uses for actuator
links. It does not serialize the application configuration. Security settings
and credentials—including bearer tokens, Basic passwords, JWT/HMAC secrets,
client secrets, and signing keys—are excluded, as are fields not explicitly
added to the snapshot type. The dashboard still displays the returned server
address and port; applications that previously consumed the full configuration
JSON from this endpoint must migrate to this two-field shape.

With `local_only: true`, BootUI accepts only loopback bind addresses, including
`127.0.0.1` and `::1`. A non-loopback address such as `0.0.0.0`, `::`, or a
private/public interface causes standalone startup to fail before a listener
is created, and the embedded router API returns a policy error. Embedded
routes also reject non-loopback peers; custom Axum servers must provide
`ConnectInfo<SocketAddr>` for these routes to work. Scafra's server adapter
provides it automatically.

With `local_only: false`, BootUI requires `security.enabled: true` and valid
Scafra credentials. BootUI applies authentication to every dashboard route,
even if `security.permit_all` names one of those routes. Without valid
authentication, standalone startup fails before binding and the checked
embedded API returns an error. Scafra does not terminate TLS: bind to a trusted
interface, restrict direct access with a firewall, and put the dashboard behind
a trusted HTTPS terminator before allowing network access. Do not expose
BootUI publicly without those protections.

When using Scafra's runner, enable its `bootui` Cargo feature; the facade links
the optional dependency and starts it with the effective config/profile after
HTTP bind. A direct BootUI package dependency alone does not select runner capabilities.

The active profile can be selected from either supported configuration format:

~~~yaml
scafra:
  profiles:
    active: dev

scheduler:
  enabled: true
  tasks:
    cleanup:
      enabled: true
      interval_ms: 60000

startup:
  banner: true
  show_config: true
~~~

Scafra then loads `application-dev.yaml` or `application-dev.properties` after
the base configuration. If no active profile is configured, `default` is used.

Services can register a task with `register_scheduled_task!("cleanup", 60000,
CleanupService::cleanup)`. The task is disabled unless `scheduler.enabled` is
`true`; each task can override its interval or be disabled independently.

The scheduler uses a fixed-delay policy: the first run waits one interval, and
each later run waits one interval after the previous callback finishes. A
registration never overlaps itself; elapsed intervals are not queued for
catch-up. Callbacks run on Tokio's blocking pool and cannot be forcibly
interrupted once running. The standard runner awaits scheduler shutdown before
application shutdown hooks. See the [scheduler guide](guides/scheduler.md)
for interval validation, cancellation, metrics, failure handling, and
distributed-deployment limits.

## Project layout

Applications generated by the CLI use compile-time source discovery:

~~~text
my-app/
├── Cargo.toml
├── src/resources/application.yaml
├── README.md
├── tests/
└── src/
    ├── main.rs
    ├── main/
    │   ├── controllers/
    │   ├── services/
    │   ├── repositories/
    │   ├── beans/
    │   ├── config/
    │   ├── models/
    │   └── errors/
    └── resources/
~~~

The monolith starter additionally includes a bounded `src/main/modules/catalog/`
module; the other starters do not create that directory.

'#[scafra::main]' discovers the module tree during compilation, so new Rust files
under 'src/main/' participate without adding manual 'mod' declarations to
'main.rs'. Rust visibility and imports remain normal and explicit inside those
files. Public graph providers and their dependencies are resolved at startup
through typed constructors. Existing components outside the graph continue to
use their registered default construction path. Applications with an
application-owned build pipeline can also use 'scafra_build::discover_graph'.

The CLI writes fixed, inspectable files: a Cargo manifest, configuration
defaults under `src/resources/`, a `#[scafra::main]` entry point, standard
responsibility directories under `src/main/`, and the shape-specific sample.
API and monolith starters add an application-level Serde dependency for their
JSON models; web and service starters do not.

For Spring-style lifecycle extension points, annotate a struct with
'#[post_processor]' and implement 'BeanPostProcessor'. It receives typed
component metadata before and after initialization. The application context
is intentionally typed metadata plus lifecycle orchestration, rather than a
global 'Any' service locator.

## Guarantees, failures, and escape hatches

Starter selection and validation happen in the CLI before project generation.
Unknown kinds are rejected, existing destinations—including dangling
symlinks—are never overwritten, and the destination name is normalized for
Cargo package naming. Generated source then receives ordinary Rust compiler
and macro diagnostics. At runtime the current runner loads and validates the
supported configuration sources, initializes foundation logging, registers
the generated routes, and uses Scafra's current tracing, body-limit, and
graceful-shutdown behavior. A generated startup failure emits the bounded
`application_startup_failed` event with an `error_kind` of `configuration`,
`address`, `lifecycle`, or `web`; it does not print arbitrary provider or
configuration error text. Direct callers of `scafra::run` still receive the
typed `StartupError` for application-owned handling.

Generation writes the complete project into a temporary sibling directory and
moves it into place only after every file has been written. A filesystem error
while staging removes that temporary directory and leaves the requested
destination absent. The destination is checked again immediately before the
move, and the completed directory is published with an atomic no-replace move
on Linux, macOS, and Windows, so a destination created concurrently is
preserved. Other Rust targets use `std::fs::rename`, whose replacement behavior
depends on the operating system. The repository's focused CLI and
non-listener integration checks cover this preflight and compilation behavior.
The live route/shutdown smoke remains a
release-gate check in an environment that permits loopback listeners.

The convention is optional. Edit or replace the generated controllers,
services, providers, and configuration; use `build_router()` and the
`scafra::web::axum`/Tower re-exports for lower-level HTTP composition; or
replace `#[scafra::main]` with an application-owned Axum/Tokio entry point when
you need a custom server boundary. That entry point must declare the application
modules manually so static route registrations remain linked. Applications
that explicitly use `scafra_build::discover` can instead include its generated
module bridge. Tokio is not a
stable public Scafra re-export, so an application-owned Tokio entry point should
declare `tokio` directly. Axum can use the `scafra::web::axum` re-export or a
direct `axum` dependency. A custom server-builder API is not part of the
current starter contract. Replacing `#[scafra::main]` transfers configuration,
startup, and graceful-shutdown ownership to the application; `build_router()`
only builds the router and does not perform that orchestration.

Starter generation and typed startup composition are current. The standard
'#[scafra::main]' path constructs controllers with their injected services and
beans before serving routes.
Runtime filesystem scanning, reflection-based discovery, a global mutable
container, and string-key dependency lookup are **Rejected for now** as the
primary architecture.

## Configuration

The default configuration convention is relative to the process working
directory. For compatibility with generated and existing projects, Scafra
uses `src/resources/` when that directory exists; otherwise it uses the working
directory itself. It does not search parent directories or the executable
directory. Convention-based files are optional, so an application with no
configuration files receives typed defaults.

Use an explicit directory or file when the application can start from more
than one working directory, especially in containers and production. The
directory and file are selected exactly; explicit paths are required to exist
and never fall back to the convention-based root. Relative explicit paths are
resolved against the process working directory when loading starts; absolute
paths do not depend on that directory. `SCAFRA_CONFIG_DIR` and
`SCAFRA_CONFIG_FILE` provide selectors to the standard runner, and cannot be
set together:

~~~bash
SCAFRA_CONFIG_DIR=/etc/my-app/config SCAFRA_PROFILE=production ./my-app
SCAFRA_CONFIG_FILE=/etc/my-app/application.yaml ./my-app
~~~

The public loader supports the same contract. `config_dir` selects an exact
directory, `file` selects one required YAML, YML, or properties file, and the
older `root` method preserves its application-root convention (`src/resources/`
when present, otherwise the root itself):

~~~rust
use scafra::{ConfigLoader, ScafraConfig};

let config = ConfigLoader::new()
    .config_dir("/etc/my-app/config")
    .profile("production")
    .load_validated::<ScafraConfig>()?;

let config = ConfigLoader::new()
    .file("/etc/my-app/application.yaml")
    .load_validated::<ScafraConfig>()?;
~~~

An explicitly selected directory must exist and be a directory. Its
conventional files remain optional; if none are present, Scafra uses typed
defaults plus environment variables and programmatic overrides. This keeps
configuration-free applications supported. An explicitly selected file must
exist and be a regular YAML, YML, or properties file. Missing, invalid,
unreadable, or malformed explicit sources fail loading with a typed
`ConfigError`; no defaults are substituted for a missing selected source.
Profile files beside an explicit file are still optional and use the selected
profile name.

The `scafra dev` command accepts `--config-dir DIR` or `--config-file FILE`.
Relative values use the directory where `scafra dev` was invoked. The watcher
passes the resolved absolute path to the child process and watches the selected
configuration source for changes. With neither option, generated projects run
from their project directory and use `src/resources/` by convention. A
configuration-free app can omit both selectors.

The precedence is typed defaults, base YAML/YML/properties files, profile
YAML/YML/properties files, sorted `SCAFRA_*` environment variables, then
explicit loader overrides:

~~~yaml
server:
  host: 127.0.0.1
  port: 8080
  # Optional; unset keeps the historical unlimited processing time.
  timeout: 30 # request-processing seconds; explicit null disables
logging:
  level: info
  backtrace: off
~~~

The equivalent focused properties form is:

~~~properties
server.host=127.0.0.1
server.port=8080
server.timeout=30
logging.level=info
logging.backtrace=off
~~~

Set `SCAFRA_PROFILE=test` to activate the matching YAML, YML, and properties
profile files. For example, `SCAFRA_SERVER_PORT=9000 cargo run`
changes the listening port without changing source code. `RUST_LOG` remains an
explicit advanced tracing-filter override; invalid directives fall back to the
typed `logging.level` without echoing the directive.

`SCAFRA_PROFILE` selects the profile before files are merged. It takes
precedence over `scafra.profiles.active` in the base file; if neither is set,
Scafra uses the `default` profile. Profile files are applied in YAML, YML, then
properties order. Environment names after the `SCAFRA_` prefix map to
configuration paths. The historical form `SCAFRA_SERVER_PORT` resolves to
`server.port` when the serialized schema has one matching path. Use a double
underscore (`__`) to mark a path boundary explicitly; single underscores then
remain part of a field name. For example, `SCAFRA_SECURITY__BEARER_TOKEN` sets
`security.bearer_token`, and
`SCAFRA_SCHEDULER__TASKS__CLEANUP__INTERVAL_MS` sets
`scheduler.tasks.cleanup.interval_ms`. A historical single-underscore name is
accepted only when it resolves to one schema path. Unknown, ambiguous, or
duplicate environment overrides fail loading. Matching variables are
processed in sorted name order. `SCAFRA_PROFILE` selects the profile before
files are merged; the runner's `SCAFRA_DEV_CHILD` and `SCAFRA_DEV_RELOAD`
controls are not configuration overrides. `ConfigLoader::profile` selects a
profile explicitly in application code, while `override_value` is the final
per-key override for programmatic callers. Missing convention-based candidate
files are optional, but unreadable, malformed, or incorrectly typed values
fail loading.

The standard runner loads and validates `ScafraConfig` before initializing
logging, discovering application components, or binding the listener. A
derived `Config` can mark `String` and `Option<T>` fields as required with
`#[config(required)]`; blank strings and absent options then fail during
`load_validated` or typed `Properties::load`. Built-in validation errors expose
the configuration key and safe reason through `ConfigError::validation_details`;
the general `Display` and `Debug` forms stay redacted. Errors from custom
validators are redacted by default; a custom validator should expose details
only when those details are known not to contain configured values. Startup
logs report a bounded error category and never format arbitrary configuration
errors.

For development, keep safe defaults in `application.yaml`, use the `dev`
profile for local-only settings, and pass secrets through environment
variables. For tests, use `SCAFRA_PROFILE=test` or a test-specific
`ConfigLoader::config_dir` and `env_prefix`; restore process environment
variables after each test. For production, set `SCAFRA_CONFIG_DIR` or
`SCAFRA_CONFIG_FILE`, select an explicit profile, and inject secrets from the
deployment environment or secret manager. For Docker, copy configuration to a
stable container path and set `SCAFRA_CONFIG_DIR=/etc/my-app/config`; do not
depend on the container's startup working directory. Scafra does not load
`.env` files implicitly. Environment overrides are read at load time.

The standard runner passes its validated effective `ScafraConfig` and active
profile to BootUI after the application listener binds. BootUI does not reload
configuration for its standard startup snapshot. The snapshot is allow-listed
to the server address and profile; credentials and other settings remain
redacted. For custom router composition, use
`scafra_bootui::try_layer_with_config_and_profile` with the same effective
configuration value. The compatibility `layer` helper uses the standard
loader, so custom applications should prefer the checked config-taking API.

`server.timeout` (also `SCAFRA_SERVER_TIMEOUT`) defaults to a 30-second
request-processing deadline. Valid values are 1–86400 seconds; explicit YAML
`null` deliberately disables this processing timer. When the deadline expires, Scafra cancels the in-flight request
future and returns `504 Gateway Timeout` with the JSON error code
`request_timeout` (see [HTTP API errors](http-errors.md)). The deadline
covers security middleware, request body extraction, and handler processing
until the response is created. It does not cover establishing a connection or
receiving request headers, and it ends when the handler returns the response;
streaming response bodies can continue afterward. Cancellation does not undo
external side effects the handler already performed. An omitted value keeps the finite default. Scafra uses 504 to identify this server-side
processing deadline; 408 describes the server waiting for the client to finish
sending its request.

