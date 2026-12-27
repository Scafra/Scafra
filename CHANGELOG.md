# Changes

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
