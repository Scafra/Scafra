# Changes

## 2.0.2

Fixes found by people using 2.0.1, and the fixes the new CI checks found.
Update with `cargo update`. The crates of 2.0.2 ask for each other at
2.0.2, so update them together.

**Security**

- A web socket, a stream of events and a gRPC stream no longer act as their
  user after the login has run out: the JWT `exp` (plus leeway), the end of a
  session, or the expiry of an API key. `CurrentUser::current()` is `None`
  from then on, and the connection is closed (`server.login_expiry: close`,
  the default) or stays open without a user (`forget`). A tenant named by a
  header or domain is not resolved for a login that ran out. A logout
  elsewhere or changed roles do not end open work before the login runs out;
  see the threat model. (#37)

**Changed behaviour**

- A connection over `server.max_connections` is answered `503 Service
  Unavailable` with `Retry-After` and closed, instead of waiting unanswered
  until a keep-alive connection closes. HTTP/2 without TLS gets GOAWAY
  `REFUSED_STREAM`; with TLS the connection is closed without a handshake.
  `server.max_connections` is now `10000` (was `1024`). Projects made by
  `scafra new` before 2.0.2 write `max_connections: 1024` in
  `application.yaml`: raise it or remove the line. On Linux Scafra warns and
  admits fewer connections when `ulimit -n` is too low. New keys:
  `server.reject_overflow` (`true`; `false` keeps the 2.0.1 behaviour),
  `server.max_overflow_connections` (`128`),
  `server.overflow_retry_after_seconds` (`1`),
  `server.overflow_timeout_seconds` (`1`). (#45)
- The listening sockets use `server.listen_backlog` (`4096`, 1–65535). 2.0.1
  listened with 128, so with many clients connecting at once the first answer
  came after a retry, about 2 seconds for 2,000 clients. Linux caps the value
  at `net.core.somaxconn`, and a larger value is logged with the effective
  one. (#45)
- `./app --help`, `-h` and `help` in a web program print its commands and how
  settings are written, and exit 0, instead of starting the server. So does a
  command followed by `--help`, such as `./app migrate --help`, which used to
  run the migrations. With `startup.reject_unknown_commands: none` the
  arguments are left to the application, as before. (#33)
- A plain `#[id]` on a column that the migrations give no default, identity,
  integer type or trigger stops the build with SCF0301 and suggests
  `#[id(assigned)]` (with the `uuid` feature for a `Uuid`). Before, SQLite
  saved such rows with NULL as the key and `list` failed afterwards. An entity
  that only reads such a table must now write `#[id(assigned)]` or
  `unchecked`. (#36)
- `#[authenticated]`, `#[roles]` and `#[scopes]` on a route stop the build
  without the `security` feature. On a controller the application still
  refuses to start. A library crate with such routes must turn on `security`
  of its own `scafra` dependency to build by itself. (#23)
- A function with `#[on_message]` whose call meets an open circuit no longer
  uses its attempts: the message waits until the circuit lets a call through,
  messages with the same key wait behind it in order, and other keys go on. A
  test that expects such a message to become a dead letter, and then calls
  `app.settle()`, now waits for the circuit and fails after 30 seconds. Set
  `messaging.circuit_wait: false` for the old behaviour, or
  `messaging.circuit_wait_limit_ms` to stop waiting after a while. New keys
  also `messaging.circuit_wait_max_ms` (`5000`) and `messaging.circuit_waiting`
  (twice the `concurrency`). An error of your own made from
  `scafra::resilience::Rejected` must write `#[error("{0}")]` instead of
  `#[error(transparent)]` for the open circuit to be seen.
  `ClientError::Rejected` now has the `Rejected` as its `source()`; its text is
  unchanged. (#40)
- A long request can lose its user in the middle when its login runs out
  (#37).
- `ServerConfig`, `MessagingSettings` and the other sections with new settings
  have new fields. Code that builds one field by field must add
  `..Default::default()`.

**Fixed**

- With the outbox and no broker, a message stays in `scafra_outbox` until
  every `#[on_message]` function in the process has handled it, or it became a
  dead letter. Before, it was removed when the memory broker received it, so a
  stop or a crash lost it. After a restart such messages are sent again to
  every function (at least once; use `once`). `messaging.memory_held` (`1000`)
  and `messaging.memory_lease_ms` (`5000`) set the limit and the lease. (#35)
- `scafra add` in a workspace member or an extension that inherits `scafra`
  with `workspace = true` also writes the new crates in
  `[workspace.dependencies]` of the root, with the same source as `scafra`, so
  Cargo can read the manifest again. When the root cannot be changed, it stops
  before it changes anything. (#31)
- `scafra add actuator` removes the `/health` controller that
  `scafra new --kind service` wrote, when it is unchanged, so the service
  starts. If it was changed, the command says which route to remove.
  `scafra explain SCF0120` describes the conflict. (#32)
- `scafra add` checks every part before it writes a file. In the library of an
  extension, parts with an example (`flags`, `graphql`, `languages`, `mcp`,
  `ai`, `test`) stop with a message to run them in `example/`. (#47)
- `scafra add test` no longer writes a second module `tests` when
  `src/main.rs` has one inline or there is a `src/tests/` folder; the test goes
  in `src/not_found_test.rs`. The test it writes is formatted as `cargo fmt`
  writes it. (#46)
- `CurrentUser::current()` and `Tenant::current()` are known inside
  `Socket::open`, `LiveEvents::run` and `send`, and gRPC response streams.
  New: `CurrentUser::with_expiry` and `CurrentUser::expires`. (#37)
- `TestApp::with_tenant` works with `#[scafra::test(server)]`. (#38)
- On SQLite, deleting or changing a row that an `on delete restrict` or
  `on update restrict` reference still uses answers 409 `invalid_reference`
  instead of 500. An error raised by a trigger of the application is
  unchanged. (#39)
- `Path<(A, B)>` on a route function stops the build when the tuple has
  another number of values than the path has parameters; on a controller
  route, when it has fewer than the controller path and the route path have
  together. (#21)
- A route return type that is not an answer, such as `Json<T>` without
  `T: Serialize`, is named at the return type with the missing trait, before
  Axum's `Handler<_, _>` message. (#22)
- An unknown configuration key, and a value that breaks a rule such as
  `server.timeout: 0`, name the file and line, such as `application.yaml:3`,
  also for a value in a YAML flow mapping. `UnknownKey.source` can end in
  `:line`. The answer of `POST /actuator/configuration/reload` names files
  relative to the configuration folder; the log keeps the full path. (#19)
- Debug builds of worker and cli programs show why startup failed, with its
  causes. Release builds never show it. (#41)
- An environment variable such as `SCAFRA_CLIENTS_LAGER_URL` for an entry that
  a file names is refused with `did you mean SCAFRA_CLIENTS__LAGER__URL?`.
  (#42)

**Documentation**

- `docs/configuration.md` describes `application.toml` and the order in which
  files, profiles, imports, the environment and the command line win. (#34)
- The guide shows how an error type with `#[derive(Problem)]` can be the error
  of a `#[job]`: derive `thiserror::Error` as well. (#43)
- The guide covers `#[derive(Row)]`, `Query<Page>`, `#[id(assigned)]` with the
  `uuid` package, the import `scafra::web::{ETag, IfMatch}`,
  `form.blank_field` and the addresses of versioned routes such as
  `/api/v2/...`. (#44)
- `scafra explain SCF0210` explains the message for a return type that is not
  an answer. (#22)

**CI**

- Every part is added to every kind of `scafra new`, with `cargo metadata`
  after each, and one project of each kind with many parts is built, tested
  and started with the packaged crates. (#31, #32)

**Known**

- `Path<(A, B)>` on a controller route with more values than the controller
  path and the route path have together still builds and answers 500: the
  router may be nested under a prefix with more parameters. (#21)
- An enum with only `#[derive(Problem)]` cannot be the error of a `#[job]`;
  see the guide. (#43)

## 2.0.1

Fixes for what a new developer meets first, found by trying 2.0.0 from
crates.io. Update with `cargo update`; nothing has to change in an
application, except as said under **Changed behaviour**.

**Changed behaviour**

- A release build no longer starts with a development profile (`dev`,
  `development`, `local`, `test`) that only `scafra.profiles.active` in a file
  selects, because it would accept the development token. Set the profile of
  the environment, such as `SCAFRA_PROFILE=production`, or
  `SCAFRA_PROFILE=dev` to run with development settings anyway;
  `startup.allow_development_profile_in_release: true` allows it always.
  Images from `scafra package` and the Kubernetes files already set
  `production`.
- A web program stops with "Did you mean `migrate`?" when its first argument
  looks like a misspelled command, such as `migrere`, instead of starting the
  server. Other arguments still reach the application.
  `startup.reject_unknown_commands` is `typos` (default), `all` or `none`.
- `StartupConfig` and `DataConfig` of `scafra-config` have new fields for
  the new settings. Code that builds one of them field by field must add
  `..Default::default()`; reading the configuration is not affected. The
  sections of the configuration become `#[non_exhaustive]` in 3.0, so that a
  new setting breaks nothing.

**Fixed**

- Projects that use `scafra-views` from crates.io build again, as do
  `scafra new --kind fullstack` and `scafra add views`: they stopped with
  "cannot find `__scafra_module` in `scafra_views`". `scafra-jobs`,
  `scafra-telemetry`, `scafra-devui`, `scafra-plan` and `scafra-grpc-build`
  had the same gap.
- A syntax error in a file under `src/main/` shows its file, line and column,
  and an unclosed bracket is explained instead of "cannot parse string into
  token stream".
- Tests in files under `src/main/` can take components as arguments, such as
  `report: Arc<OrderReport>`.
- An empty configuration file, one with only comments, an empty section such
  as `server:` and an empty profile file no longer cause a "configuration
  structure conflict" when an environment variable sets a value.
- `scafra add notifications` also adds `scafra-client` and `scafra-channels`
  and asks for a database, so the project builds.
- `scafra add admin`, `batch`, `api-keys`, `passkeys`, `seaorm` and
  `notifications` ask for postgres, mysql or sqlite when the project has no
  database, and stop in scripts without changing anything.
- `scafra add security`, `accounts` and `jwks` write a development token to
  the dev and test profiles, so the application starts and its tests pass
  before production is set up. `ai`, `vault`, `aws`, `azure` and `google` say
  which keys must be set before the application starts.
- `scafra add oidc`, `ldap` and `saml` add `scafra-session`, so the
  application starts.
- `scafra new` writes a `.gitignore` for web, api, service and monolith
  projects; the worker template passes Clippy 1.100 and later; the web
  template uses `#[provides]` instead of `#[bean]`.
- `scafra generate repository products` uses an existing table `products`
  instead of `productses`.
- The test from `scafra add test` and `scafra generate test` signs in as a
  user, so it passes with security on.
- Commands exit quietly when their output is closed early, such as
  `scafra explain config | head`.
- `scafra config schema` prints the `$schema` path relative to the
  configuration file, and the AGENTS.md of new projects describes
  `scafra expand` as it is.
- The README of the `scafra` crate and the documentation ask for version 2.0,
  not 0.1, so their examples resolve.
- Configuration errors show the line of a value of the wrong type and of a
  key written twice, and the timeout is named `server.timeout`.
- Unknown environment variables are reported with their full name, and
  Kubernetes service-link variables such as `SCAFRA_PORT=tcp://…` are ignored
  (`startup.ignore_service_link_variables`).
- A database address for another database than the program is built for,
  such as `postgres://` in an SQLite project, is refused at start with a
  clear message.

**New**

- The build stops when a route function takes `Path` but its path has no
  `{name}`, which always answered 500, and when `Json`, `Form`, `Multipart`
  or `Bytes` is not the last argument of a route.
- `#[scheduled]` and `#[job]` without the `jobs` feature say to run
  `scafra add jobs`.
- Startup warns when the selected profile has no file, and suggests the
  closest name (`startup.warn_missing_profile_file`).
- With `data.log_error_detail` (default: debug builds only) the log of a
  failed statement includes the database's message, such as which table is
  missing. Responses never include it.

**Documentation**

- Every crate has a README on crates.io.
- The README and getting started install `scafra` from crates.io, with
  `scripts/install.sh`, `install.ps1` or the release binaries, and need no
  source checkout.
- The release process, the configuration reference
  (`configuration.reload_seconds`, `LiveSettings`), Rust 1.94 as the minimum,
  `#[provides]` in the guides, the `scafra_cache` import in the guide and 60
  broken links are corrected.

**Known**

- `#[roles]` without the `security` feature still builds and the application
  refuses to start. A check at build time would need a new helper in `scafra`
  that 2.0.0 lacks, and 2.0.1 macros must keep working with it.
- A missing `Serialize` on a route's return type still gives Axum's
  `Handler<_, _>` message; a macro cannot see it.

## 2.0.0

The first stable release of 2.0. It is 2.0.0-rc.4 with these changes:

**Security**

- A JWT whose `nbf` (not before) is a number below 0 or from 2^64 on, such as
  `1e25`, is compared by Scafra itself. `jsonwebtoken` passed over such a time,
  so a token signed with a right key that begins in the far future was good at
  once. It came with rc.4 and earlier.

**Fixed**

- Graph errors name a source with `/` on every system.
- `scafra new` writes a path that Cargo can follow when the project folder is
  reached through a link, as on macOS.

## 2.0.0-rc.4

Applications that work with rc.3 need no change, unless they use one of the types at
the end of this section, or have a value that breaks one of their own rules.

**New**

- Services can know each other by their certificates (mTLS): `server.tls.client_ca`,
  `security.certificates` and `ClientCertificate`. `scafra-client` uses a renewed
  certificate without a restart.
- `LiveSettings<T>` and `logging.level` change while the application runs, with
  `configuration.reload_seconds` or `POST /actuator/configuration/reload`.
- `cache.store: layered` keeps values in the memory of each instance and in Redis, and
  removes them from all instances when one of them changes something.
- `messaging.format: cloudevents` and `cloudevents-structured`. An application receives
  both, and messages without them, whatever it sends.
- An experiment: HTTP/3, with the feature `http3` and `server.tls.http3`.
- An experiment: `scafra dev --hot` puts new code into the running application.

**Faster**

- A request with a JWT costs much less, because the signature of a token is checked
  once and not each time. The time is still checked for each request, and a key that
  the provider withdraws ends what it signed. `security.jwt.remember: 0` turns it off.
- Lines in the log about a request, and the measurements, cost less.

**Corrected**

- `#[validate(...)]` on a field of a `#[derive(Config)]` type was described, and did
  nothing. It is checked when the application starts now, so a value that was wrong all
  the time stops it.

**Change this in your code**

- Lines in the log have the request as `request` in JSON.
- New fields: `JwtConfig::remember`, `SecurityConfig::certificates`,
  `CacheSettings::local_ttl_seconds`, `OneCache::local_ttl_seconds`,
  `MessagingSettings::format` and `source`, `ClientSettings::certificate_reload_seconds`,
  and `TlsOptions::clients` and `http3`. Code that writes such a struct out needs them,
  or `..Default::default()`.

## 2.0.0-rc.3

Applications that work with rc.2 need no change, unless they use one of the types at
the end of this section.

**New**

- `scafra-admin`: pages for the data, the jobs and the flags of an application in
  production. `scafra add admin`.
- `scafra-security-ldap` and `scafra-security-saml`: logins with a company account in
  Active Directory, OpenLDAP and SAML 2.0. `scafra add ldap` and `scafra add saml`.
- `scafra-flags`: switches for some users, roles, customers or a percentage, that
  change while the application runs. `scafra add flags`.
- `scafra-batch`: large runs that go on where they stopped. `scafra add batch`.
- `scafra-ai`: Claude, OpenAI and servers that speak like OpenAI, with tools, values,
  streams, conversations, and documents that are found by meaning. `scafra add ai`.
- `scafra::data::Vector`: a column for `pgvector`.
- Jobs in a chain: `Flow` runs jobs one after the other and several at a time.
  `JobQueue` has `start_flow`, `find_flow`, `retry_flow`, `cancel_flow`, `add_once`
  and `retry_failed`.
- `scafra-client`: `Call::stream` reads an answer while it comes, and
  `Refusal::retry_after` says when to ask again.
- `scafra::request::carried` keeps the user and the customer for work that goes on
  after the route.
- `mcp.enabled: false` keeps tools for the application itself.

**Corrected**

- Applications with many components used more of the stack than needed while they
  started, and a debug build could stop with a stack overflow.
- A longer time limit for one call in `scafra-client` was cut off by that of the client.

**Change this in your code**

- `QueueState` has the new state `Held`, for jobs that wait for others in a flow,
  `QueueCounts` the field `held`, `Refusal` the field `retry_after`, and `Input` of a
  report the variant `RowText`. All four are `#[non_exhaustive]` now, so a `match` on
  them needs `_`. `McpSettings` has the field `enabled`.

## 2.0.0-rc.2

**Security. Upgrade from rc.1**

- A JWT without `iss` or `aud` was accepted when the configuration names an issuer or
  audiences.
- Memory: a client that left early could make `Passwords` hash more at once than it
  should, and `#[idempotent]` without Redis could keep 10 GB of answers. It keeps 64 MB.
- A limit by address counts an IPv6 network of 64 bits as one client, and a limit by
  user keeps tenants apart.
- `scafra-proxy` stays below the path in `proxy.url`, and removes headers that an old
  system may believe, such as `X-Real-IP`.

[The review](docs/security-review.md) has the details. It is our own, and not an
independent one.

**New**

- A test asks for a component by naming it as an argument: `async fn sums(app:
  TestApp, prices: Arc<Prices>)`.
- `scafra dev` and `cargo run` keep the port open while a new version starts. Whoever
  calls in between waits a moment and is not refused, except on Windows.
- Secrets from Azure Key Vault and Google Secret Manager: `scafra-config-azure` and
  `scafra-config-google`. Files in Azure and Google Cloud are tested against programs
  that imitate them.
- Podman works like Docker for `scafra dev`, tests and packages.
- `scripts/install.sh` and `install.ps1` install the finished command from a release.
- `scripts/check-semver.sh` finds changes that would break an application.

**Corrected**

- `scafra new` and `scafra package` on Windows, when the project and Scafra are on
  different drives.
- `#[on_start]` and the other hooks can be ordinary functions, `#[derive(Labels)]` works
  on an enum alone, and a handler can return `DataError`.
- rust-analyzer showed two mistakes on `#[scafra::main]` that were not there.
- The first build of an application with a database is about ten seconds shorter. Copy
  `[profile.dev]` from a new project to get all of it.

**Change this in your code**

- Errors such as `AppError`, `StartupError` and `ConfigError`, and enums that may
  get more variants, are `#[non_exhaustive]` now. A `match` on them needs `_`. This
  is the last chance before 2.0.0 to leave room for more without breaking anything.

## 2.0.0-rc.1

Everything that was planned for 2.0 is here. From now on only mistakes are
corrected before 2.0.0.

**New since beta 2**

- `scafra-graphql`: GraphQL with services in resolvers, roles on fields and a
  limit for how much one question may ask.
- `scafra-mcp`: methods with `#[tool]` for AI agents, with the same rules for
  access as routes.
- `scafra-languages`: errors, forms and pages in the language of the reader, with
  the common ones in eight languages. `scafra add languages`.
- OpenAPI 3.2 with `openapi.spec: 3.2`, which describes server-sent events, and
  an AsyncAPI document for messages.
- The feature `mimalloc`, which new projects have, for more requests per second.
- Guides from Spring Boot, ASP.NET Core, Laravel and Symfony, four example
  projects, and documentation of every public type.
- New projects have an `AGENTS.md`, and `docs/llms.txt` is for tools that read
  the documentation.
- A threat model, a procedure for weaknesses, a list of every package (SBOM), and
  tests with random input against settings, routes, tokens and forms.

**Faster**

Small answers take a third of the time that they took in beta 2, and a request
holds 0.7 kB in the layers of Scafra where it held 17.7 kB. An application with
`starter-api` needs 19 packages less, and its program is 12.8 MB. See
[the measurements](docs/performance.md), also of six other frameworks and of where
Scafra does not win.

**Corrected**

- Security: with several tenants in one application, a result of `#[cached]` and
  the answer to an `Idempotency-Key` could be given to another tenant. Upgrade if
  you use tenants together with either of them.
- Own names below `clients`, `oidc.dev_users` and other maps in the settings were
  refused as unknown.
- `scafra-notifications` and passkeys did not build in a project where nothing
  else used random UUIDs.
- The build explains 32 common mistakes with what to write instead, such as a
  route without a path. `range(min = 5, max = 1)` is a mistake now.
- The log says why a database did not answer.
- Packages with known weaknesses have been replaced.

**Change this in your code**

- `FieldError` has the new field `limits`. Make one with `FieldErrors::add`, or
  give the field `Default::default()`.
- Answers are compressed with gzip. Add the feature `brotli` for Brotli.
- New projects have `lto = "fat"` in their release profile: a smaller program that
  takes about a minute more to build. `"thin"` works as before.
- The ids of a request in `Correlation` are `Arc<str>` and not `String`.

## 2.0.0-beta.2 and before

See [Upgrading](docs/upgrading.md) for the way from 0.1.
