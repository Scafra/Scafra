# Scafra

Scafra is a web application framework for Rust, for teams that come from
Spring Boot, Quarkus, Micronaut, ASP.NET or Laravel and want the same comfort
with the speed and safety of Rust. Everything that can be checked is checked
when the program is built: a missing component, an ambiguous one, a duplicate
route or a misspelled qualifier stops the build with the file, the line and a
suggestion.

> **2.0** is the stable line, and 2.0.1 the newest release: 51 crates on
> [crates.io](https://crates.io/crates/scafra) and the command `scafra` for
> Linux, macOS and Windows at the
> [GitHub releases](https://github.com/Scafra/Scafra/releases/latest). The
> complete path from a route to PostgreSQL works and is tested. Read
> [what is not there yet](#what-is-not-there-yet) too.

```rust
use scafra::prelude::*;

#[get("/hello")]
async fn hello() -> &'static str {
    "Hello from Scafra"
}

#[scafra::main]
async fn main() {}
```

That is [a complete application](examples/minimal/src/main.rs).

## Install

You need Rust 1.94 or newer. Install the command `scafra` in one of three ways:

```bash
# From crates.io, built on your machine:
cargo install scafra-cli

# A finished command for Linux or macOS, checked against its sum:
curl -fsSL https://raw.githubusercontent.com/Scafra/Scafra/main/scripts/install.sh | sh
```

```powershell
# A finished command for Windows:
irm https://raw.githubusercontent.com/Scafra/Scafra/main/scripts/install.ps1 | iex
```

The scripts put `scafra` in `~/.scafra/bin`; `SCAFRA_VERSION=v2.0.0` chooses a
version. You can also download the archives and their sums yourself from the
[releases](https://github.com/Scafra/Scafra/releases). To use the crates in an
existing project without the command:

```toml
[dependencies]
scafra = { version = "2.0", default-features = false, features = ["web"] }
```

## Start a project

The `crud` starter needs Docker or a PostgreSQL server; `fullstack` needs only
Rust. [Getting started](docs/getting-started.md) takes you through the first
application.

```bash
scafra new                               # asks for a name and a kind
scafra new shop --kind crud              # an API with a database
scafra new shop --kind fullstack         # or a site with accounts and login
cd shop
scafra dev                               # builds, runs and restarts on changes
```

The `crud` starter has a table, a migration, validation, sign-in, an API
description at `/docs` and tests. PostgreSQL starts in a container by itself.
`fullstack` has pages with registration, login, forgotten passwords, confirmed
mail addresses and a code from a phone. The other kinds are `web`, `api`,
`service`, `monolith`, `worker`, `cli` and `extension`.

## From a route to the database

```rust
#[derive(Debug, Clone, Serialize, Deserialize, Entity, Schema)]
#[entity(table = "orders")]
pub struct Order {
    #[id]
    pub id: i64,
    pub customer: String,
    pub total_cents: i64,
}

/// Create, find, update, delete and paging come from `Crud`.
#[repository]
pub trait Orders: Crud<Order, i64> {
    #[query("select * from orders where customer = :customer order by id")]
    async fn by_customer(&self, customer: &str, page: Page) -> Result<Slice<Order>, DataError>;
}

#[service]
pub struct OrderService {
    orders: Arc<dyn Orders>,
}

impl OrderService {
    /// `Ok` commits. `Err`, a panic or a cancelled request rolls back.
    #[transactional]
    pub async fn rename(&self, id: i64, customer: String) -> Result<Order, DataError> {
        let mut order = self.orders.get(&id).await?;
        order.customer = customer;
        self.orders.update(&order).await
    }
}

/// Finds one order.
#[roles("clerk")]
#[get("/orders/{id}")]
async fn find(orders: Arc<dyn Orders>, Path(id): Path<i64>) -> Result<Json<Order>> {
    Ok(Json(orders.get(&id).await?))
}
```

[`examples/orders`](examples/orders) is the whole application with tests. The
[guide](docs/guide.md) explains each part.

## What you get

| Area | In this version |
| --- | --- |
| Components | Constructor injection, `Arc<dyn Trait>`, lists, conditions, three lifetimes, qualifiers, defaults that give way, components from libraries, modules with a boundary |
| HTTP | Functions and controllers, every Axum extractor, `Valid<T>`, versions, large files, `application/problem+json`, Tower layers on application, controller and route, plain Axum routers |
| Data | PostgreSQL, MySQL and SQLite through SQLx: migrations, generated repositories, SQL that is checked when you build, `#[transactional]` and `Tx`, several databases. Redis is an extension |
| Events | `#[on_event]` in the transaction, after it, or in the background |
| Jobs | `#[scheduled]` with cron and time zones, one instance at a time, and a clock that tests can move |
| Pages | Templates that the compiler checks, forms with errors at the field, HTMX, and mail |
| Live | Web sockets and server-sent events |
| Security | Routes are closed unless opened, logins in a cookie, OpenID Connect, Basic, bearer token and JWT with JWKS, roles, scopes and rules in functions, passwords with Argon2id, codes from a phone, rate limits, an audit log, safe headers and strict CORS |
| Operations | Health with live, ready and startup, Prometheus metrics, OpenTelemetry, reports and log levels while it runs, HTTPS with certificates that are renewed, one deadline for the whole shutdown |
| Configuration | Files, profiles, environment, typed settings, `Secret<T>`, and every mistake listed at once |
| API description | OpenAPI 3.1 or 3.2 from your types and comments, AsyncAPI for messages, and a page to try it during development |
| Other protocols | gRPC on the same port, GraphQL, and tools for AI agents with MCP |
| Between services | Typed clients with retries and circuit breakers, Kafka, NATS and RabbitMQ with an outbox and an inbox, a queue of jobs, caches |
| Languages | Pages, mail and errors in the language of the reader, with eight languages to begin with |
| Tests | `#[scafra::test]` starts the application in memory or on a port, with a database for each test, replaces components and signs in users |
| Development | Databases start in containers by themselves, errors in the build are shown in the browser, and the Dev UI shows each request with its SQL |
| Tools | `scafra new`, `dev`, `test --watch`, `add`, `generate`, `explain`, `db`, `openapi diff`, `package`, `doctor` and more |

## How fast it is

One application, written in nine ways and measured with the same load, had these
requests per second. Scafra has its standard protections on.

| | Small JSON | One row | Change a row | HTML page | JWT login | All mixed |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| **Scafra** | 167,263 | 38,138 | 22,001 | 31,291 | 164,754 | 35,686 |
| Quarkus | 115,389 | 38,254 | 18,489 | 23,223 | 35,575 | 31,780 |
| ASP.NET Core | 110,098 | 27,338 | 14,704 | 17,627 | 78,052 | 23,613 |
| Micronaut | 74,963 | 25,738 | 18,656 | 6,873 | 38,127 | 17,082 |
| Spring Boot | 22,156 | 18,384 | 15,413 | 7,041 | 23,630 | 13,033 |

Reading a row is a draw with Quarkus, and bare Axum without any protections is
faster at small JSON and login. The login is the best case, where the same token
comes again. [Performance](docs/performance.md) has all of it, and how to repeat it.

## What is not there yet

- The [API stability policy](docs/api-stability.md) still calls itself
  proposed: no maintainer approval of it is recorded, so it describes the
  intended rules for 2.x rather than a promise.
- Nobody outside the project has reviewed the security.
  [Our own review](docs/security-review.md) found six weaknesses in rc.1, which
  are corrected, and the [threat model](docs/threat-model.md) says what has been
  thought of.
- CI runs the whole test suite on Linux x86_64 and ARM64 and on Windows, where
  it passes. On macOS (Intel) it runs too, but does not pass completely yet.

## Documentation

- [Getting started](docs/getting-started.md): the first application
- [Guide](docs/guide.md): every feature with a short example
- [Upgrading from 0.1](docs/upgrading.md)
- [Configuration](docs/configuration.md) and
  [its reference](docs/configuration-reference.md)
- [Application reference](docs/application-reference.md),
  [errors](docs/http-errors.md), [security](docs/security.md) and
  [modules](docs/modules.md)
- [Contributing](docs/contributing.md)

## Work on Scafra

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
# The same tests on each database:
SCAFRA_TEST_DATABASE_URL=postgres://postgres@localhost/postgres \
SCAFRA_TEST_MYSQL_URL=mysql://root:root@localhost/test \
  cargo test -p scafra --features postgres,mysql,sqlite,chrono,jobs --test databases -- --include-ignored
# Applications outside the workspace, because they select other features:
cargo test --manifest-path tests/shop/Cargo.toml
cargo test --manifest-path tests/extensions/Cargo.toml
cargo test --manifest-path tests/portal/Cargo.toml
cargo test --manifest-path tests/operations/Cargo.toml
cargo test --manifest-path tests/keycloak/Cargo.toml
```

## License

MIT OR Apache-2.0.
