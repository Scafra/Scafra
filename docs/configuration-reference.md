# Settings

Every key that Scafra reads, with its default and its limits. Extensions add
their own; `scafra config schema` writes a file that gives an editor the keys of
your application, with explanations. See [where settings come
from](configuration.md) for files, profiles and the environment.

## Sources, precedence and validation

Use `ConfigLoader::load_validated::<ScafraConfig>()`. The standard runner does
this before building application resources or binding its listener. Values are
resolved at startup, and most of them stay as they are until the application is
started again; no recompilation is needed. Two kinds change while it runs:
`logging.level` and the sections that components read as `LiveSettings<T>`.
They are read again every `configuration.reload_seconds` (`0`, the default, is
never) or when an operator asks at `POST /actuator/configuration/reload`. A
wrong value changes nothing, and other changed values are only reported as
needing a restart. See
[settings that change while the application runs](guide.md#settings-that-change-while-the-application-runs).

For every ordinary runtime property below, supported sources are **YAML, YML,
properties, profile files, environment and programmatic overrides**. Precedence
is typed defaults → `application.yaml` → `application.yml` →
`application.properties` → the same three extensions for the active profile →
environment → `ConfigLoader::override_value`. Later sources win. Explicitly
selecting a base file replaces the base-file search, while profile files still
come from that file's directory. A selected file/directory must exist; missing
conventional files inside a valid directory are optional.

Use double underscores between path components and preserve underscores within
a field: `server.max_request_body_bytes` becomes
`SCAFRA_SERVER__MAX_REQUEST_BODY_BYTES`. The prefix is followed by **one**
underscore. Names that the application chooses, such as those of clients,
databases and groups of consumers, work the same way: `SCAFRA_CLIENTS__STOCK__URL`
sets `clients.stock.url`, and `STOCK_ROOM` is also the client `stock-room` of a
file. A single-underscore name such as `SCAFRA_CLIENTS_STOCK_URL` is
refused, because the name of a client can contain `_`; when a file has the
client `stock`, the error suggests `SCAFRA_CLIENTS__STOCK__URL`. Legacy
single-underscore names work only when the serialized schema
identifies exactly one path. Duplicate environment spellings resolving to one
path, ambiguous names, invalid names and unknown fields fail. Secret fields
omitted by serialization remain supported injection targets. Sequence values
can use YAML flow syntax, for example `security.jwt.audiences=[api]` in a
properties file. Only schema-declared list leaves accept sequences; mappings
or positional sequences cannot replace framework configuration structs.

Framework namespaces are checked against compiled capabilities before merging;
later overrides cannot erase unavailable security intent. Optional sections
require their feature even if `enabled: false`. Domain namespaces remain
available for application `Properties<T>`. Diagnostics omit invalid values;
avoid putting credentials in property names or filesystem paths, which are
location metadata. Negative values, integer overflow and invalid scalar types
fail deserialization, then typed validation checks the bounds below. Bounds are
inclusive. `usize` values must also fit the target platform.

`server.request_timeout_seconds` remains an input compatibility alias for
`server.timeout`; serialization uses `timeout`. Aliases are normalized before
merging, so they follow source precedence. Supplying both names in one source
or both programmatic spellings is an error. Use the canonical name in new code.

## Server and shutdown

Types are Rust types with their corresponding Serde representation. A duration
with a `_seconds` or `_ms` suffix is an integer in that unit, not a duration
string. Server keys are always recognized by `scafra-config`; runtime HTTP
consumption requires the facade `web` feature or a standalone `scafra-web`
server. Shutdown settings are independent of HTTP.

| Canonical key | Type | Effective default | Unit; validated range | Runtime owner and operational implications | Valid example; rejected example |
| --- | --- | --- | --- | --- | --- |
| `server.host` | `String` | `127.0.0.1` | Literal IPv4/IPv6 address, validated before composition | Facade constructs listener address. `0.0.0.0` exposes all IPv4 interfaces; no DNS lookup or TLS is implied. | `127.0.0.1`; blank string |
| `server.port` | `u16` | `8080` | TCP port; 1–65535 | Managed listener. An occupied port produces a bind error. Prebound lower-level listeners may use OS-assigned port 0. | `8081`; `0` |
| `server.timeout` | `Option<u64>` / integer or null | `30` | Seconds; 1–86400, or explicit null | Router handler deadline; bounds occupied request work. A missing value retains 30 seconds; null deliberately removes this deadline. | `45`; `0` |
| `server.max_request_body_bytes` | `usize` | `1048576` | Bytes; 1–1073741824 | Global extractor and streaming ceiling. Increasing it increases permissible per-request work; no unlimited setting. | `2048`; `0` |
| `server.header_read_timeout_seconds` | `u64` | `10` | Seconds; 1–3600 | Managed HTTP/1 header-completion deadline, including slow header transmission. | `3`; `0` |
| `server.idle_timeout_seconds` | `u64` | `60` | Seconds; 1–86400 | Managed transport inactivity timer reset by successful read/write progress. It also bounds silent clients before routing; ongoing traffic can keep a connection alive. | `20`; `0` |
| `server.listen_backlog` | `u32` | `4096` | Connections; 1–65535 | The backlog of the listening socket: connections that the kernel has completed but the server has not accepted yet. When it is full, Linux drops further SYNs and clients retry after 1 s, 3 s and so on. Linux caps it at `net.core.somaxconn` (4096 by default since Linux 5.4); a larger value is logged at startup with the effective one. Also used for the actuator port and the dashboard. 2.0.1 used 128, which delayed the first answer for 2,000 clients connecting at once by about 2 s at p99 in a measurement; with 1024 it took about 50 ms, and for 10,000 clients 4096 gave 0.47 s instead of 1.2 s. Not used for a port that `scafra dev` keeps open. | `1024`; `0` |
| `server.max_connections` | `usize` | `10000` | Concurrent managed connections per listener; 1–1000000 | Connection admission, retaining the permit through a protocol upgrade until its IO is released. An idle keep-alive connection took about 14 KB and a busy one about 20–23 KB in a measurement on Linux. With `reject_overflow`, on Linux, a listener admits fewer when the soft limit of open files (`ulimit -n`) leaves no room: it keeps 64 files and, without TLS, `max_overflow_connections` free, and warns at startup. This is best effort and per listener: the actuator port, the dashboard and files that handlers open share the same limit. What happens over the limit is set by `server.reject_overflow`. This is not a per-IP or request-concurrency limit. 2.0.1 had `1024`; a project made by `scafra new` before 2.0.2 sets `1024` in `application.yaml`. | `32`; `0` |
| `server.reject_overflow` | `bool` | `true` | Boolean | A connection over `max_connections` is accepted and answered `503 Service Unavailable` with `Retry-After`, `Connection: close` and no body, then closed. The request is never parsed: the server waits for its first bytes, answers HTTP/2 without TLS (prior knowledge) with SETTINGS and GOAWAY `REFUSED_STREAM` instead, and reads and throws away at most 64 KiB so that the answer is not lost to a reset. With TLS no handshake is made: the connection is closed at once, so the client fails at once instead of waiting. HTTP/3 refuses such a connection either way. `false` leaves the connection waiting in the backlog of the system until a connection is closed, and admits `max_connections` without looking at the limit of open files, as in 2.0.1; the client may wait until its own timeout. The keys apply to the application listener, the actuator port and the dashboard; the serving functions of `scafra-web` without a configuration use the defaults. A warning is logged at most once a minute while the limit is reached. | `false`; nonboolean string |
| `server.max_overflow_connections` | `usize` | `128` | Connections answered at once over `max_connections`; 1–100000 | Bounds what answering overflow can cost: a connection over this budget too is closed at once without an answer. Each one holds a file descriptor for at most `overflow_timeout_seconds`. | `16`; `0` |
| `server.overflow_retry_after_seconds` | `u64` | `1` | Seconds; 0–86400 | The `Retry-After` of the `503` for a connection over the limit. | `5`; `86401` |
| `server.overflow_timeout_seconds` | `u64` | `1` | Seconds; 1–60 | How long one connection over the limit may take in all to send the start of its request, receive the answer and close. A client that sends nothing is closed after it. | `2`; `0` |
| `server.max_header_bytes` | `usize` | `32768` | Bytes; 8192–1048576 | Hyper HTTP/1 parser buffer ceiling and HTTP/2 decoded header-list ceiling. These protocol-specific limits are not identical accounting rules. | `16384`; `8191` |
| `server.http1_keep_alive` | `bool` | `true` | Boolean | Hyper HTTP/1 persistent connections. False trades additional connection setup for shorter connection reuse. | `false`; nonboolean string |
| `server.http1_max_headers` | `usize` | `100` | Header fields; 1–1000 | Hyper HTTP/1 parser field-count ceiling, separate from byte accounting. | `50`; `0` |
| `server.http2_max_concurrent_streams` | `u32` | `200` | Concurrent streams per connection; 1–10000 | Hyper HTTP/2 advertised/enforced per-connection stream concurrency; bounds multiplexed request work independently of TCP connection count. | `80`; `0` |
| `shutdown.grace_period_seconds` | `u64` | `30` | Seconds; 1–86400 | Converts to `ShutdownPolicy` for HTTP drain, lifecycle and graph resource cleanup. Cooperative async work is bounded where the executor applies the policy. | `5`; `0` |
| `shutdown.force_after_grace` | `bool` | `true` | Boolean | False deliberately permits unbounded waiting by policy-aware cleanup. True stops waiting/aborts owned cooperative work; it cannot terminate synchronous code or reverse side effects. | `false`; nonboolean string |

The 30-second processing default gives ordinary request/response services a
finite request occupancy budget consistent with the existing 30-second default
drain budget. A single request cannot keep the default server busy indefinitely.
This is a production guard, not a promise that every workload finishes within
30 seconds. Disabling the processing timer leaves transport inactivity active;
long quiet operations must also choose an adequate inactivity budget. These
per-request and per-connection limits are not a whole-process memory quota.
HTTP/2 stream concurrency multiplies by admitted connections; size both for the
application's memory and workload budget. Choose a larger explicit budget for long operations or explicitly
disable it when the embedding deployment supplies a suitable policy.

The deadline uses deadline-first tie behavior and drops the handler future on
expiry, returning HTTP 504 with `request_timeout`. It does not cover response
body streaming after headers, preempt blocking synchronous code, cancel detached
background work, guarantee cancellation of external operations, or roll back
external side effects. Independently configure clients/databases for their own
deadlines. Resource and scheduler cancellation requests similarly do not promise
that a synchronous callback has stopped. See the lifecycle discussion in the
[design](architecture/cfg-01-design.md). A grace period applies to each
policy-aware drain/cleanup wait, not an advertised whole-process wall-clock
shutdown SLA. `AsyncResourceSet` callbacks receive an advisory policy: the
framework awaits reverse cleanup, and the resource implementation must enforce
any deadline it promises. Setting `force_after_grace: true` does not force-stop
arbitrary resource callbacks.

### Added in 2.0

| Key | Default | Meaning |
| --- | --- | --- |
| `server.error_format` | `problem` | `legacy` sends errors as 0.1 did |
| `server.security_headers` | `true` | Adds conservative browser protection headers |
| `server.compression` | `true` | Compresses responses when the client accepts it |
| `server.cors.allowed_origins` | empty | Exact origins, or a single `*`. No other site may call by default |
| `server.cors.allowed_methods` | GET, HEAD, POST, PUT, PATCH, DELETE | |
| `server.cors.allowed_headers` | authorization, content-type, x-request-id | |
| `server.cors.exposed_headers` | location, x-request-id | Headers that scripts may read |
| `server.cors.allow_credentials` | `false` | Cannot be combined with `*` |
| `server.cors.max_age_seconds` | `600` | |
| `shutdown.readiness_delay_seconds` | `0` | Time from `/ready` turning `DOWN` until the listener closes. Part of the grace period |
| `logging.format` | text | `json` writes one object per line |
| `server.versioning.by` | `path` | `path`, `header`, `query` or `media_type` |
| `server.versioning.name` | depends on `by` | The name of the header or the parameter |
| `server.versioning.default` | none | The version of a request that names none |
| `server.versioning.deprecated` | `[]` | Entries with `version`, `since`, `sunset` and `link` |
| `redis.url` | none | With `scafra-redis`. `redis://` or `rediss://`. Without it, a debug build starts a server in a container. Secret |
| `redis.connections`, `redis.timeout_ms` | `4`, `5000` | |
| `openapi.enabled` | debug builds only | `true` or `false` decides for every build |
| `openapi.path`, `openapi.docs_path` | `/openapi.json`, `/docs` | |
| `openapi.spec` | `3.1` | The version of the format. `3.2` also describes the events of `LiveEvents<T>` |
| `openapi.title`, `openapi.version` | from `Cargo.toml` | |
| `data.url` | none | `postgres://`, `mysql://` or `sqlite://`. Without it, a debug build starts a server in a container. Secret |
| `data.dev_service` | `true` | `false` stops that |
| `data.databases.<name>.url` | none | A further database, opened with `Databases::open`. The limits of `data` can be set for each |
| `data.max_connections`, `data.min_connections` | `10`, `0` | |
| `data.acquire_timeout_seconds` | `5` | How long a call waits for a connection |
| `data.idle_timeout_seconds`, `data.max_lifetime_seconds` | `600`, `1800` | |
| `data.migrate` | debug builds only | `false` stops startup while migrations are pending |
| `data.log_error_detail` | debug builds only | `true` puts the text of the database, such as `relation "orders" does not exist`, in the log entry of a failed statement; `false` keeps it at the level `debug`. It can hold values from a statement or a row, and is never part of an answer |
| `server.rate_limit` | none | How often one address can call the application, such as `300/1m` |
| `server.trusted_proxies` | `[]` | Addresses and networks that are believed when they name the client in `X-Forwarded-For` |
| `server.tls.certificate`, `server.tls.key` | none | Files in the PEM format. Needs the feature `tls` |
| `server.tls.client_ca` | none | Clients must show a certificate that one of these has signed |
| `server.tls.client_certificates` | `required` | `optional` lets clients without a certificate connect too |
| `server.tls.http3`, `server.tls.http3_public_port` | `false`, none | An experiment. Needs the feature `http3` |
| `server.login_expiry` | `close` | Added in 2.0.2. When the login that opened a web socket, a stream of events or a gRPC stream runs out (the `exp` of a token, the end of a session or of an API key), `close` ends it: a socket with code 1008, a gRPC stream with `UNAUTHENTICATED`. `forget` keeps it open without a user. Either way `CurrentUser::current()` is `None` after then |
| `server.tls.reload_seconds` | `60` | How often the files are looked at |
| `security.session.enabled` | `false` | Logins in a cookie, with `scafra-session` |
| `security.session.cookie` | `session` | Its name. `__Host-` is put before it |
| `security.session.idle_timeout_seconds`, `lifetime_seconds` | `1800`, `43200` | After no use, and at most |
| `security.session.persistent` | `false` | Keeps the cookie when the browser is closed |
| `security.session.secure`, `same_site` | `true`, `lax` | `secure: false` is not allowed in production |
| `security.session.login_path` | none | Where a person who opens a protected page is sent |
| `security.session.trusted_origins` | `[]` | Other sites whose pages may send requests with the cookie |
| `security.passwords.memory_kib`, `iterations`, `parallelism` | `19456`, `2`, `1` | Argon2id |
| `security.passwords.min_length` | `10` | |
| `security.certificates` | `[]` | Services by a `name` in their certificate, with `roles`, `scopes` and `tenant`. Needs `server.tls.client_ca` |
| `security.jwt.remember` | `1000` | How many tokens are remembered after the check of their signature, each until it expires. `0` checks it every time |
| `configuration.reload_seconds` | `0` | How often the files are read again for `LiveSettings` and `logging.level`. `0` is never |
| `security.audit.database` | `false` | Also keeps the audit log in the table `scafra_audit` |
| `actuator.port`, `actuator.host` | none | The endpoints on a port of their own |
| `actuator.role` | `admin` | Who can read reports on the port of the application |
| `jobs.enabled`, `jobs.timezone` | `true`, `UTC` | |
| `jobs.tasks.<name>.*` | none | `enabled`, `cron`, `timezone`, `every` and `delay` replace those in the code |
| `devui.enabled` | `true` | Debug builds with the feature `devui` |
| `telemetry.enabled`, `telemetry.endpoint` | `true`, none | The collector, with OTLP over HTTP |
| `telemetry.headers`, `telemetry.attributes` | empty | Headers are secret |
| `telemetry.service_name` | from `Cargo.toml` | |
| `telemetry.traces`, `metrics`, `logs` | `true` | |
| `telemetry.sample_ratio` | `1.0` | The part of the traces that is kept |
| `telemetry.metrics_interval_seconds` | `60` | |
| `redis.sessions`, `redis.rate_limits` | `false` | Shares them between instances |
| `mail.url`, `mail.from`, `mail.timeout_seconds` | none, none, `15` | With `scafra-mail`. The address is secret |
| `oidc.issuer`, `oidc.client_id`, `oidc.client_secret` | none | With `scafra-security-oidc` |
| `oidc.address` | none | The address of the application for browsers. Production needs it |
| `oidc.scopes` | `[profile, email]` | Besides `openid` |
| `oidc.name_claim`, `oidc.roles_claim` | `sub`, `roles` | `realm_access.roles` is a claim inside another |
| `oidc.after_login`, `oidc.after_logout` | `/` | |
| `oidc.timeout_ms` | `10000` | |
| `ldap.kind` | `standard` | Or `active_directory`. With `scafra-security-ldap` |
| `ldap.urls`, `ldap.start_tls`, `ldap.ca_file` | none, `false`, none | The servers. A connection without encryption is refused, except to this computer |
| `ldap.bind_dn`, `ldap.bind_password` | none | Who the application signs in as to find people. The password is secret |
| `ldap.base`, `ldap.group_base` | none | Where people and groups are |
| `ldap.user_filter`, `group_filter`, `name_attribute` | depend on `kind` | |
| `ldap.roles.<role>` | none | The groups that give the role |
| `ldap.attributes` | `[]` | More attributes for your own `LdapUsers` |
| `ldap.page`, `ldap.after_login`, `ldap.timeout_ms` | `true`, `/`, `5000` | |
| `saml.address` | none | The address of the application for browsers. Production needs it. With `scafra-security-saml` |
| `saml.metadata` | none | A file or an `https://` address of the provider |
| `saml.issuer`, `saml.login_url`, `saml.certificates` | none | The provider, when it has no metadata |
| `saml.entity_id` | `{address}/login/saml/metadata` | What this application is called at the provider |
| `saml.name_attribute`, `saml.roles_attribute` | `NameID`, `Role` | |
| `saml.roles.<role>` | none | The values that give the role. Without any, the values are the roles |
| `saml.after_login`, `saml.timeout_ms` | `/`, `10000` | |
| `admin.role`, `admin.viewer_role` | `admin`, none | Who may change everything, and who may see it. With `scafra-admin` |
| `admin.title`, `admin.reports`, `admin.logout_path` | name of the application, all, none | |
| `flags.rules.<flag>` | none | `value`, `users`, `roles`, `tenants`, `percent`, `split`, `from`, `until`. With `scafra-flags` |
| `flags.refresh_ms` | `5000` | How often an instance reads rules that others changed |
| `scafra.import` | `[]` | Other places with settings: a file, `folder:`, `vault:`, `aws-secret:`, `aws-parameters:` |
| `data.replica_url` | none | A copy of the database for `#[transactional(read_only)]`. Secret |
| `data.tenants.mode` | `row` | `row`, `schema` or `database` |
| `data.tenants.from` | none | `user`, `subdomain` with `domain`, or `header` with `header` |
| `data.tenants.url`, `max_connections` | none | With `mode: database`. `{tenant}` is the name of the customer. Secret |
| `jobs.queue.enabled`, `concurrency` | `true`, `10` | `enabled: false` leaves the work to other instances |
| `jobs.queue.retries`, `retry_delay_ms`, `poll_ms` | `4`, `5000`, `1000` | |
| `security.api_keys.max_days` | `365` | The longest life of a key. `security.api_keys.enabled: true` accepts them |
| `redis.idempotency`, `redis.channels` | `false` | Shares them between instances |
| `graphql.depth`, `graphql.complexity` | `15`, `500` | How deep a query may go, and how many fields it may have |
| `graphql.introspection` | not in production | Whether clients can read the schema |
| `languages.cookie` | none | A cookie with the language that a user has chosen. With `scafra-languages` |
| `mcp.instructions` | none | Tells AI agents how to use the tools together |
| `mcp.enabled` | `true` | `false` keeps the tools for `scafra-ai` only |
| `mcp.address`, `mcp.authorization_server` | none | Where agents find the application, and where a user signs in |

The libraries have their settings in the table at the top of their documentation:
`clients` and `outbound` in `scafra-client`, `cache`, `messaging`, `kafka`, `nats`,
`amqp`, `ai`, `storage`, `grpc`, `channels`, `passkeys` in `scafra-keys`, and `proxy`.

### Streaming bodies and route overrides

The framework uses byte accounting while bodies are polled; it does not buffer
the full request or read ahead. A trustworthy over-limit size hint or declared
`Content-Length` can reject early. Actual bytes are still counted regardless of
the declared length. Hyper owns HTTP framing: bytes beyond a shorter
`Content-Length` are not part of that same request body.

If a handler encounters the ceiling before returning its response, the outer
guard returns HTTP 413 and `application/json`, even if the handler swallowed the
body error:

```json
{"code":"payload_too_large","message":"request body too large"}
```

An unconsumed unknown-length body cannot be classified as oversized without
reading it. A handler that ignores the body or stops before crossing the ceiling
can respond normally. Excess bytes are never delivered through the limited
body. If the request body is forwarded as a response stream, headers can already
be committed when the limit is encountered: the stream fails, and its existing
200 status cannot become 413. Do not treat this as a universal pre-response 413
guarantee. Applications returning success before validating input own that
decision. This boundary is exercised by `unread_streams_and_response_commit_have_explicit_boundaries`.

`scafra_web::with_request_body_limit(router, bytes)` installs a typed, validated
route/router ceiling. A local ceiling can tighten the global ceiling; raising a
local value or disabling an Axum extractor limit cannot remove the enclosing
ceiling. `DefaultBodyLimit` remains available for extractor-specific tightening.
`scafra_web::with_request_timeout(router, Some(duration))` similarly tightens the
enclosing processing deadline. A longer local value or local `None` leaves an
outer deadline effective. To allow a genuinely longer route, choose an adequate
global budget explicitly; router layering cannot silently weaken it. Connection
policies belong to the listener, not individual routes.

### Server ownership

The managed adapter uses Hyper's supported HTTP/1 and HTTP/2 connection builder;
it does not introduce a second parser. HTTP/2 support is additive relative to the
previous convenience-server feature selection; the normal web closure now
includes `h2` and its transport dependencies. `FinalizedRouter` preserves its connection
options, including through nesting, and managed finalized serving uses them.
`into_router()` exposes an ordinary Axum router and therefore transfers connection
ownership to the caller. A user-owned Axum/Hyper server must configure its own
header, inactivity, connection admission and shutdown policies; middleware alone
cannot enforce those controls. Raw-router Scafra serving applies its supplied
`RouterOptions`. Use finalized serving to avoid reapplying middleware.

The header deadline is **HTTP/1-only**. There is no separate HTTP/2 absolute
header-block deadline, HTTP/2 PING keepalive policy, absolute connection lifetime,
per-IP admission policy, TLS configuration, or proxy timeout property. Transport
inactivity and header-list bounds still apply to managed HTTP/2 connections.
Reverse proxies/load balancers own additional ingress limits and TLS, and must
be configured independently. BootUI has its own optional managed listener (see
below); it inherits the same application `server.*` budgets. Admission is
per-listener, so enabling BootUI does not turn the connection count into a
process-wide aggregate ceiling.

After an HTTP upgrade (for example an application-owned WebSocket), the
application owns the upgraded protocol's inactivity and shutdown lifecycle.
The IO retains its connection-admission permit until released, so upgrades
cannot create unlimited admitted sockets. HTTP request deadlines/body accounting
and the HTTP driver watchdog do not become WebSocket/frame policies. Keep owned
session tasks and explicit protocol limits in application code.

HTTP/2 handler futures are tracked in a connection-local executor. Forced drain
closes the driver and aborts/joins its stream tasks before managed serving
returns. A cancellation request cannot preempt non-cooperative blocking code.

## Logging and startup

| Canonical key | Type | Default | Unit; validated values | Runtime owner and implications | Valid example; rejected example |
| --- | --- | --- | --- | --- | --- |
| `logging.level` | `LogLevel` / string | `info` | `off`, `error`, `warn`, `info`, `debug`, `trace`; compatibility aliases `none`, `warning` | Foundation logging initialization. `RUST_LOG` takes precedence for advanced tracing directives. More verbose levels increase diagnostic volume. | `warn`; `verbose` |
| `logging.backtrace` | `BacktraceMode` / string | `off` | `off`, `errors`; aliases `none`, `false`, `error`, `on`, `true` as strings | First logging initialization sets the process backtrace capture policy. Backtraces remain server-side. Capturing them has runtime cost. | `errors`; `always` |
| `startup.banner` | `bool` | `true` | Boolean | Facade startup banner. False suppresses the banner without changing tracing initialization. | `false`; nonboolean string |
| `startup.show_config` | `bool` | `true` | Boolean | Facade banner shows selected safe operational information when true; false shows only name/version. It is not an arbitrary config dump. | `false`; nonboolean string |
| `startup.allow_development_profile_in_release` | `bool` | `false` | Boolean | A release build stops at startup when only `scafra.profiles.active` in a file selects a profile for development (`dev`, `development`, `local`, `test`, also as `dev-eu` and the like), because its settings, such as a bearer token for development, would be accepted. `true` starts with a warning. A profile chosen with `SCAFRA_PROFILE` starts with a warning either way. Debug builds are not checked. | `true`; nonboolean string |
| `startup.warn_missing_profile_file` | `bool` | `true` | Boolean | Startup warns when a selected profile has no `application-<profile>.*` file, such as a misspelled `SCAFRA_PROFILE=prodution`, and suggests the closest name. | `false`; nonboolean string |
| `startup.reject_unknown_commands` | `UnknownCommands` / string | `typos` | `typos`, `all`, `none` | Which first arguments of a web program stop it with exit code 2 and a list of its commands, instead of starting the server. `typos` stops one that looks like a misspelled command: at most two letters from it without regard to case, or its beginning or a longer form, such as `migrere`, `migrat` or `Migrate` for `migrate`; every other argument is left to the application through `scafra::arguments()`, as in 2.0.0. `all` stops every argument that is no command. `none` stops none. Options that start with `-` are never checked, except `--help` and `-h`: with `typos` and `all`, `--help`, `-h` and `help` print the commands and how settings are written (command line, environment, profile files, files) and end with exit code 0 instead of starting the server. A command followed by `--help` or `-h`, such as `migrate --help`, prints the same and is not run. `none` leaves them to the application as well, for a program that reads its own arguments and has its own help. Programs made with `--kind worker` or `--kind cli` read their own arguments and are not checked at all. | `all`; `false` |
| `startup.ignore_service_link_variables` | `bool` | `true` | Boolean | Variables that Kubernetes makes for a service, such as `SCAFRA_PORT=tcp://…`, `SCAFRA_PORT_8080_TCP_ADDR`, `SCAFRA_SERVICE_HOST` and `SCAFRA_SERVICE_PORT` (also after a further name, as for a service `scafra-api`), are not reported as unknown settings. A bare `…_PORT` counts only with a `tcp://`, `udp://` or `sctp://` value. A name that matches a key is always read. Read from the files, before the environment. `false` reports them. | `false`; nonboolean string |

Initialization uses `try_init` and does not replace an installed global
subscriber. Applications wanting a different structured format can install
their own tracing subscriber before running Scafra. A `logging.format` setting
is not supported. `RUST_LOG` accepts tracing directives; invalid directives fall
back to the configured simple level without printing their input. Backtrace
policy takes the first initialized value and is not mutable per request.

## Security and JWT/JWKS

The facade `security` feature provides Basic/shared bearer authentication;
`jwt` adds local HS256; `jwks` adds remote RSA verification and implies `jwt`.
Selecting a feature does not turn authentication on. Configure complete
credentials when enabling it. Security and route-policy validation fail closed.
Secret/password values are never included in validation diagnostics or BootUI
snapshots. Do not print arbitrary serialized `SecurityConfig`: the shared bearer
field is serializable for compatibility, although its Debug representation is
redacted. Prefer environment injection for credentials.

| Canonical key | Type | Default | Unit; validation | Runtime owner and implications | Feature | Valid example; rejected example |
| --- | --- | --- | --- | --- | --- | --- |
| `security.enabled` | `bool` | `false` | Boolean; enabling requires a usable authenticator | Security middleware; explicitly protected declarations still require authentication when global security is disabled. | security | `true` with credential; true without authenticator |
| `security.hide_unauthorized` | `bool` | `false` | Boolean | Middleware returns hidden 404 for denied routes when true; does not authorize access. | security | `true`; nonboolean string |
| `security.bearer_token` | `Option<String>` | null | Nonblank if enabled; exact matching | Shared bearer authenticator; treat as a credential, not a role/scoped JWT. | security | injected nonblank token; blank token while enabled |
| `security.basic.username` | `Option<String>` | null | Complete pair needed; configured empty values rejected while enabled | Basic authenticator; use protected transport, and neither Basic nor shared bearer grants roles/scopes. | security | injected nonempty username; empty configured username |
| `security.basic.password` | `Option<String>` | null | Complete pair needed; configured empty values rejected while enabled | Basic authenticator; omitted from serialization and redacted in Debug. | security | injected nonempty password; empty configured password |
| `security.permit_all` | `Vec<String>` / list | `[]` | Exact application paths; no wildcard matcher | Global inherited policy exceptions; cannot remove explicit route/controller role/scope checks. Avoid broader public exposure. | security | `[/public]`; non-list scalar |
| `security.jwt.enabled` | `bool` | `false` | Boolean; requires local secret or remote provider when true | Bearer JWT verification; unavailable verifier intent never falls back to shared bearer/Basic. | jwt | `true` with secret/provider; true without either |
| `security.jwt.secret` | `Option<String>` | null | Nonblank for enabled local JWT; cannot combine with `jwk_set_uri` | Local HS256 verifier; omitted from serialization and redacted in Debug. An issuer restriction can coexist with local secret. | jwt | injected HMAC secret; blank secret |
| `security.jwt.issuer_uri` | `Option<String>` | null | HTTP(S) URL; no credentials/fragment/query in enabled JWT validation | `iss` validation; without a local secret it also selects OIDC discovery. HTTPS recommended outside controlled loopback tests. | jwt; jwks for discovery | `https://issuer.example`; URL with embedded password |
| `security.jwt.jwk_set_uri` | `Option<String>` | null | HTTP(S) URL; no credentials or fragment | Direct remote key endpoint; skips discovery. Configured query strings can be sensitive and are Debug-redacted. | jwks | `https://issuer.example/keys`; `file:///keys` |
| `security.jwt.audiences` | `Vec<String>` / list | `[]` | Enabled JWT rejects blank entries | JWT audience validation. Empty list does not disable signature/expiry validation or the library's audience-claim handling. | jwt | `[api]`; `[""]` |
| `security.jwt.required_scopes` | `Vec<String>` / list | `[]` | Enabled JWT rejects blank entries; every listed scope must be present; an empty requirement list adds no global requirement | Middleware scope checks combine with route-local requirements. Blank requirements fail validated startup. | jwt | `[profile.read]`; `[""]` while JWT enabled |
| `security.jwt.leeway_seconds` | `u64` | `60` | Seconds; 0–300 | JWT `exp` and `nbf` clock-skew tolerance. Zero explicitly disables skew; larger values extend token acceptance around time boundaries. | jwt | `0`; `301` |
| `security.jwt.cache_ttl_seconds` | `u64` | `300` | Seconds; 1–86400 | Router-owned remote key freshness. Larger windows reduce provider traffic and extend cached-key acceptance before refresh. Expired keys fail closed on provider failure. | jwks | `60`; `0` |
| `security.jwt.refresh_cooldown_seconds` | `u64` | `30` | Seconds; 1–3600 and ≤ cache TTL | Router-owned failed/unknown-key refresh throttling. Smaller values increase provider load; larger values delay discovering some rotations. | jwks | `5`; value above TTL |
| `security.jwt.connect_timeout_ms` | `u64` | `2000` | Milliseconds; 1–300000 and ≤ request deadline | Remote client's TCP/TLS connection setup deadline. Prevents stalled transport setup from occupying authentication indefinitely. | jwks | `500`; `0` |
| `security.jwt.request_timeout_ms` | `u64` | `5000` | Milliseconds; 1–300000 and ≥ connect deadline | Entire OIDC discovery plus JWKS retrieval deadline, also supplied to the remote HTTP client. Timeout denies authentication without exposing provider data. | jwks | `3000`; value below connect deadline |

Remote response size (1 MiB), no redirects, signature verification, supported
algorithm constraints, expiration requirement, authorization composition and
secret redaction are fixed security invariants. They do not have opt-out keys.
The four remote policy keys require `jwks` even when explicitly supplied at their
default values or while authentication is disabled. Cargo features cannot be
enabled through configuration.

## Actuator

Requires the facade `actuator` feature or standalone `scafra-actuator`. Actuator
credentials are separate from application credentials; enable protection when
exposing sensitive operational endpoints. Liveness reports process availability;
readiness/aggregate health evaluate the selected checks, without changing those
semantics based on configuration source.

| Canonical key | Type | Default | Unit; validation | Runtime owner and implications | Valid example; rejected example |
| --- | --- | --- | --- | --- | --- |
| `actuator.endpoints` | `EndpointSelection` / list or comma-separated string | `[]` | `health`, `live`, `ready`, `info`, `metrics`, `*`; empty disables all | Actuator router installs only selected groups and aliases. Unknown group values fail validation. | `health,ready`; `heath` |
| `actuator.health.checks` | `Vec<String>` / list | `[]` | Empty or `*` selects all; other names must exist in the graph registry | Health registry selection. Unknown readiness names fail startup or fail DOWN in legacy infallible routing. Checks run sequentially. | `[*]`; unknown registered name |
| `actuator.health.check_timeout_ms` | `u64` | `1000` | Milliseconds per selected check; 1–300000 | Health evaluator drops a timed-out async future and returns DOWN. Total evaluation may consume the sum of per-check budgets. | `500`; `0` |
| `actuator.security.enabled` | `bool` | `false` | Boolean; true requires a nonblank bearer token | Endpoint authentication runs before checks; liveness aliases are protected too. | `true` with token; true without token |
| `actuator.security.bearer_token` | `Option<String>` | null | Nonblank when enabled | Independent shared bearer; omitted from serialization/Debug values. Invalid credentials never run health checks. | injected nonblank token; blank while enabled |

## Scheduler

Requires `scheduler`; it does not require HTTP. Standard web startup forwards
the resolved `SchedulerConfig`; HTTP-free applications call
`Scheduler::try_start(&config.scheduler)` and own their runtime and shutdown.
There is no implicit job registered by enabling the feature.

| Canonical key | Type | Default | Unit; validation | Runtime owner and implications | Valid example; rejected example |
| --- | --- | --- | --- | --- | --- |
| `scheduler.enabled` | `bool` | `false` | Boolean | Scheduler starts no task loops until enabled. Enabled with no linked tasks is a valid no-op. | `true`; nonboolean string |
| `scheduler.tasks.<name>.enabled` | `bool` | `true` | Boolean; name must identify a linked registration | Scheduler task selection. Per-task false suppresses execution regardless of interval. | `false`; unknown task name |
| `scheduler.tasks.<name>.interval_ms` | `Option<u64>` | null: use registration interval | Milliseconds; 1–31536000000 (one year) when supplied | Per-task loop; first run after interval, subsequent runs one interval after callback completion. Null restores the linked baseline. | `5000`; `0` |

Task names are registered at build/link time and must be 1–64 ASCII bytes using
letters, digits, `_`, `-` or `.`. For environment variables prefer names that
remain distinct after the existing case-normalization rules, e.g.
`SCAFRA_SCHEDULER__TASKS__CLEANUP__INTERVAL_MS`. Non-overlap, fixed delay, no queued
catch-up backlog and application-local ownership are the supported scheduling
contract; there are no distributed/persistent scheduling or misfire-mode keys.
Synchronous callbacks run on Tokio's blocking pool and cannot be preempted.

### Literal scheduler names

Task names remain case-sensitive identifiers, including names containing dots
or double underscores. YAML task map keys use the literal name. In properties
and programmatic paths, the final segment is `enabled` or `interval_ms`; the
whole middle is the literal task name. For example:

```properties
scheduler.tasks.worker.tick.interval_ms=2
```

For an ordinary environment name, the task component must identify exactly one
linked registration ignoring ASCII case. To encode punctuation or distinguish
case-colliding names, use `TASK_HEX_` followed by the hexadecimal bytes of the
exact registered name. `worker.tick` is `776f726b65722e7469636b`:

```sh
export SCAFRA_SCHEDULER__TASKS__TASK_HEX_776f726b65722e7469636b__INTERVAL_MS=2
```

This is a reversible environment representation, not a renamed job. Invalid
encoding, ambiguous normal names and duplicate canonical environment targets
fail. Generic domain loaders retain ordinary schema-driven dotted-path behavior;
these task-name rules apply only to framework configuration. See the executed
[scheduler-name matrix](../crates/scafra-config/tests/scheduler_names.rs).

## BootUI

Requires `bootui` (which includes application security support). These are
BootUI's separate dashboard bind settings, not overrides of the application
listener. The standard runner receives the already resolved configuration and
profile and starts an owned dashboard server. It exposes an allowlisted server
host/port/profile snapshot rather than serializing configuration or credentials.

| Canonical key | Type | Default | Unit; validation | Runtime owner and implications | Valid example; rejected example |
| --- | --- | --- | --- | --- | --- |
| `bootui.enabled` | `bool` | `false` | Boolean | Optional dashboard startup; no dashboard listener when false. | `true`; nonboolean string |
| `bootui.host` | `String` | `127.0.0.1` | Literal IPv4/IPv6 when enabled; loopback when local-only; validated before application bind | Dashboard bind resolver. Hostnames are not resolved. | `127.0.0.2`; `localhost` |
| `bootui.port` | `u16` | `8091` | TCP port; 1–65535 | Dashboard listener. Bind failures prevent dashboard startup and are logged. | `8092`; `0` |
| `bootui.path` | `String` | `/bootui` | Non-root static absolute path; rejects control characters, patterns, query/fragment and backslash before application bind | Dashboard mount. Validated config and BootUI preparation reject root or pattern paths. | `/ops`; `/` |
| `bootui.local_only` | `bool` | `true` | Boolean; false requires enabled valid application authentication | Loopback bind and peer checks when true; mandatory dashboard authentication when false. Application `permit_all` cannot make a remote dashboard public. | `false` with auth; false without auth |

`bootui.local_only` is an explicit policy choice, not an authentication bypass.
Validated startup checks enabled BootUI bind/security intent before application
composition; standalone BootUI preparation also checks its policy. Both the
application and dashboard managed listeners consume the same `server.*` request
and connection policies and the same `shutdown` policy. Each listener applies
its own admission ceiling; there is no independent `bootui.timeout` or
`bootui.max_connections` key.

The standard runner owns `BootUiServer`, requests its shutdown when application
shutdown starts, and awaits its drain before releasing application resources.
Standalone applications can call `start_managed_with_config` and retain the
returned owner, use `request_shutdown()` then `shutdown().await`, or drop it to
abort its cooperative async serving task. The compatibility `start_with_config`
entrypoint starts an independent managed server with process-signal shutdown.
`try_layer_with_config` only installs dashboard routes into a caller-owned
server; that embedding server owns transport and drain policies. None of these
paths weakens loopback-peer checks or mandatory remote authentication.

## Profile and source controls

Profile selection occurs before profile sources are read. It is a loader
control, with its own documented ordering; it is not changed retroactively by a
profile document or by a late ordinary property override. Framework environment
`SCAFRA_SCAFRA__PROFILES__ACTIVE` and `override_value("scafra.profiles.active", ...)`
are rejected with guidance to use `SCAFRA_PROFILE` or `.profile(...)`; accepting
these after profile selection would silently ignore their intent.

| Control | Default | Validation and precedence | Consumer |
| --- | --- | --- | --- |
| `scafra.profiles.active` | no selected profile; effective name `default` | String from base document; safe profile name without traversal/path components | Profile source selector |
| `SCAFRA_PROFILE` | absent | Overrides base active profile | Profile source selector |
| `ConfigLoader::profile(...)` | absent | Overrides `SCAFRA_PROFILE`; same name validation | Profile source selector |
| `SCAFRA_CONFIG_DIR` | conventional search in cwd `src/resources` when present, otherwise cwd | Required existing directory; conflicts with `SCAFRA_CONFIG_FILE` | Base/profile source resolution |
| `SCAFRA_CONFIG_FILE` | absent | Required supported YAML/YML/properties file | Exact base-file selection |
| `ConfigLoader::root`, `config_dir`, `file` | default convention | Explicit typed selector overrides environment source selectors; `root` retains the resources convention | Source resolution |
| `ConfigLoader::env_prefix` | `SCAFRA` | Selects property environment prefix; does not rename loader controls such as `SCAFRA_PROFILE` | Schema-aware environment resolver |

## CLI, build and embedding settings

These controls belong to the CLI/compiler or an embedding runtime. They are not
application YAML properties. No `development.*`, `runtime.*`, or Cargo-feature
configuration namespace is implemented.

| Setting | Default | Mechanism and validated values | Owner |
| --- | --- | --- | --- |
| Development watch poll | 500 ms | `scafra dev --poll-interval-ms 750` > `SCAFRA_DEV_POLL_INTERVAL_MS=750` > default; integers 100–60000 ms | CLI supervisor and embedded debug supervisor; changes scan frequency/cost |
| Embedded debug reload | enabled in debug `#[scafra::main]` | `SCAFRA_DEV_RELOAD=false` disables it; CLI uses child marker to avoid nested supervisors | Generated entrypoint |
| Project shape | `web` | `scafra new NAME --kind web/api/service/monolith` | CLI templates |
| Optional capabilities | web-only starter; facade Cargo defaults empty | `scafra new NAME --features ...` generates Cargo feature selection | CLI/Cargo, requires compilation |
| Dev source selection | loader convention | `scafra dev --config-dir DIR` or `--config-file FILE`, mutually exclusive | CLI forwards source selectors |
| Tokio worker/runtime setup | Tokio runtime defaults | Custom main/Tokio builder; Tokio also recognizes `TOKIO_WORKER_THREADS` | Embedding runtime; not a Scafra operational property |
| Build discovery | conventional `src/main` for `#[scafra::main]` | Explicit `scafra_build` source-root APIs, build extension context and Cargo `OUT_DIR` | Build process |
| Controller paths/policies and required typed properties | source declarations | Existing proc-macro arguments and Config derive attributes | Compilation; runtime values still load through ConfigLoader |

## Equivalent examples

This example intentionally chooses a 2 KiB body ceiling for a small-input API.
Choose the body budget appropriate to your application's payloads. The values
below are exercised by `scafra-config/tests/operational.rs`, including all three
file extensions, profile/environment/programmatic precedence and explicit null.
The execution status of that suite is recorded in the verification report.

`application.yaml` (the same content works as `application.yml`):

```yaml
server:
  timeout: 45
  max_request_body_bytes: 2048
  header_read_timeout_seconds: 3
  idle_timeout_seconds: 20
  listen_backlog: 1024
  max_connections: 32
  reject_overflow: true
  max_overflow_connections: 16
  overflow_retry_after_seconds: 5
  overflow_timeout_seconds: 2
  max_header_bytes: 16384
  http1_keep_alive: false
  http1_max_headers: 50
  http2_max_concurrent_streams: 80
shutdown:
  grace_period_seconds: 5
  force_after_grace: false
```

Equivalent `application.properties`:

```properties
server.timeout=45
server.max_request_body_bytes=2048
server.header_read_timeout_seconds=3
server.idle_timeout_seconds=20
server.listen_backlog=1024
server.max_connections=32
server.reject_overflow=true
server.max_overflow_connections=16
server.overflow_retry_after_seconds=5
server.overflow_timeout_seconds=2
server.max_header_bytes=16384
server.http1_keep_alive=false
server.http1_max_headers=50
server.http2_max_concurrent_streams=80
shutdown.grace_period_seconds=5
shutdown.force_after_grace=false
```

`application-production.yaml`, overriding two values for a smaller-input service:

```yaml
server:
  max_request_body_bytes: 400
shutdown:
  grace_period_seconds: 4
```

Environment overrides use the actual schema-aware names:

```sh
SCAFRA_PROFILE=production \
SCAFRA_SERVER__MAX_REQUEST_BODY_BYTES=700 \
SCAFRA_SHUTDOWN__GRACE_PERIOD_SECONDS=7 \
SCAFRA_SERVER__TIMEOUT=12 \
SCAFRA_DEV_RELOAD=false cargo run
```

Programmatic resolution (requires an existing configuration directory):

```rust
use scafra::{ConfigLoader, ScafraConfig};

let config = ConfigLoader::new()
    .config_dir("src/resources")
    .profile("production")
    .override_value("server.max_request_body_bytes", "800")
    .override_value("shutdown.grace_period_seconds", "8")
    .load_validated::<ScafraConfig>()?;
```

This resolves a typed value; custom composition must pass it to its consumers.
To supply overrides to the generated application, pass the loader itself:

```rust
fn configured_loader() -> scafra::ConfigLoader {
    scafra::ConfigLoader::new()
        .config_dir("src/resources")
        .profile("production")
        .override_value("server.max_request_body_bytes", "800")
        .override_value("shutdown.grace_period_seconds", "8")
}

#[scafra::main(config_loader = crate::configured_loader)]
async fn main() {}
```

The hook is a synchronous function path returning `ConfigLoader`. It runs once
inside the Tokio runtime, after the entry function body and before validation,
logging, graph construction or listening. The standard runner loads that loader
once and forwards the same final configuration to all its runtime owners,
including the dashboard profile snapshot. Existing `#[scafra::main]` uses
`ConfigLoader::new()` and retains its behavior. Unknown, duplicate or non-path
macro options fail compilation.

Custom entrypoints can use `scafra::run_with_loader(loader).await`, or
`scafra::run_with_loader_and_resources(loader, |config| async move { ... })` to
build a `FinalizedRouter` and an `AsyncResourceSet` from the authoritative
validated configuration. These APIs require `web`, like the standard runner.
The facade always narrows the loader's capability mask to compiled features.
Loading a separate config does not change a running application. Lower-level
composition can pass `scafra::router_options(&config)` to router finalization
and `config.shutdown.policy()` to serving/resource cleanup. A supplied finalized
router retains the options it was finalized with.

`Debug` for `ConfigLoader` (also when nested in `Properties<T>`) reports source
selection metadata and an override count, omitting all override names and
values, including application-owned secrets.

To explicitly opt out of request processing timeout, use `server.timeout=null`
in properties, `server: {timeout: null}` in YAML/YML,
`SCAFRA_SERVER__TIMEOUT=null`, or `.override_value("server.timeout", "null")`.
`server.timeout=0`, body limit 0, invalid/unknown keys and integer overflow are
rejected; an absent timeout never opts out.
