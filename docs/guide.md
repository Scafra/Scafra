# Guide

Every example here is copied from [`tests/guide`](../tests/guide), an application
that is compiled and tested. Larger ones are part of the test suite too:
[`examples/orders`](../examples/orders) uses PostgreSQL,
[`tests/shop`](../tests/shop) uses SQLite, events, files and versions,
[`tests/graph`](../tests/graph) has every way to connect components, and
[`tests/showcase`](../tests/showcase) uses the less common features.

## Cargo features

| Feature | Gives |
| --- | --- |
| `web` | HTTP |
| `postgres`, `mysql`, `sqlite` | A database. The first one that is selected is the main one |
| `openapi` | The API description, and a page to try it during development |
| `security`, `jwt`, `jwks` | Sign-in with a token or a password, with JWT, and with an identity provider |
| `accounts` | Users with a password and a code from a phone. `scafra add sessions` gives logins in a cookie |
| `jobs` | `#[scheduled]` |
| `actuator` | Health, build information, metrics and reports |
| `telemetry` | Logs, metrics and traces to an OpenTelemetry collector |
| `devui` | Pages that show what the application does while you develop it |
| `tls` | HTTPS without a proxy |
| `http3` | An experiment: HTTP/3 beside HTTP/1 and HTTP/2 |
| `hotpatch` | An experiment for development: `scafra dev --hot` puts new code into the running application |
| `brotli` | Compresses answers with Brotli too, which is smaller than gzip. Adds 1 MB and some seconds to a build |
| `starter-api` | `web`, OpenAPI, PostgreSQL, security with JWT and JWKS, and health |
| `mimalloc` | Memory from [mimalloc](https://github.com/microsoft/mimalloc) and not from the system, for more requests per second. New projects have it. Leave it out when the program has its own `#[global_allocator]` |
| `test` | `#[scafra::test]`. Put it under `[dev-dependencies]` |
| `worker` | A program without a web server |
| `uuid`, `chrono`, `decimal` | Those types in columns and in the API description |

An application also needs `serde` when it derives `Serialize` or `Deserialize`.

## Components

<!-- code: tests/guide/src/components.rs `[service]` -->
```rust
#[service]
pub struct OrderReport {
    orders: Arc<dyn Orders>, // the one type that implements the trait
    postman: Arc<Postman>,
    settings: Settings<PostSettings>,
}
```

A struct with `#[service]` is created once from its fields. It needs no
`Default` and no `new`. A field can be a trait: when exactly one component
implements it, that one is used, so replacing an implementation changes nothing
where it is used.

A function can provide any type, also one from another crate:

<!-- code: tests/guide/src/components.rs `[provides]` -->
```rust
#[provides]
pub fn client() -> reqwest::Client {
    reqwest::Client::new()
}
```

Two components of one type are told apart by a type, so a typing mistake is a
build error:

<!-- code: tests/guide/src/components.rs `[qualifier]` -->
```rust
pub struct Primary;

#[provides]
#[qualifier(Primary)]
pub fn primary() -> String {
    "primary".into()
}

#[service]
pub struct Addresses {
    #[qualifier(Primary)]
    address: Arc<String>,
}
```

`#[provides(default)]` and `#[service(default)]` give way to another component
of the same type. The connection pool of the framework is such a default, so
providing your own `PgPool` is enough to replace it.

### Several components, conditions and lifetimes

| Write | Meaning |
| --- | --- |
| `Vec<Arc<dyn Channel>>` | Every component that implements the trait, by `order` |
| `Option<Arc<Clock>>` | `None` when nothing provides it |
| `Lazy<Report>` | Made at the first use. It also breaks a circle |
| `#[service(when = "mail.kind = smtp")]` | Used when the configuration has this value |
| `#[service(scope = request)]` | One for each request. Take it as `Scoped<Basket>` in a route |
| `#[service(scope = transient)]` | One for each component that needs it |
| `#[state]` on a field | Made with `Default` and not injected |
| `#[service(keep)]` | Kept although nothing asks for it |

`scafra explain Checkout` tells why a component was chosen, and
`scafra explain conditions` shows which conditions are met.

A missing component, two that fit, or a circle stops the build:

```text
error: Scafra graph is missing dependency `Missing` required by `Service` at src/node.rs:7
         type: crate::node::Missing
         help: add `#[service]` to `Missing`, or return it from a public `#[provides]` function
```

### Components from a library

The library ends its `lib.rs` with `scafra::module!();`. Adding it to
`Cargo.toml` is enough when it is in the same repository, or when its name
begins with `scafra-`. Name every other library, and those behind a Cargo
feature:

<!-- code: tests/guide/src/main.rs `[modules]` -->
```rust
#[scafra::main(modules(greeting_kit))]
async fn main() {}
```

### An extension for a service

A library that connects to a service takes `Extension` in its provider. It gives
a health check, metrics, and a container for development and tests.
`scafra-redis` is an example, and uses nothing that your own library cannot use.
See the [documentation of the module](../crates/scafra/src/extension.rs).

### Modules with an inside and an outside

Rust makes `pub(crate)` items visible to the whole application. A boundary makes
them visible to one module:

<!-- code: tests/guide/src/stock.rs `[boundary]` -->
```rust
// src/stock.rs
scafra::boundary!();

pub mod shelf; // Scafra reaches the components in it
pub use shelf::Shelves; // other modules reach this
```

`crate::stock::shelf::...` in another module stops the build and names the
place. `scafra::boundary!(events);` opens one submodule. In a test,
`app.assert_no_module_cycle()` fails when two modules need each other.
`scafra explain modules` shows which module uses which.

## Start and stop

<!-- code: tests/guide/src/hooks.rs `[hooks]` -->
```rust
#[on_start] // before the server accepts connections
async fn warm(cache: Arc<Cache>) -> Result<(), CacheError> {
    cache.fill().await
}

#[on_ready] // when the server accepts connections
async fn announce() {}

#[on_shutdown(order = 1)] // after the last request
fn stop(cache: Arc<Cache>) {
    cache.close();
}
```

The functions can be `async` or not. Within a kind, a lower `order` runs first.
An error in `on_start` stops the application and closes what was opened.

At a stop signal, `/ready` turns `DOWN` first. The server keeps answering for
`shutdown.readiness_delay_seconds`, then finishes the running requests, runs
`on_shutdown` and closes resources. All of it shares
`shutdown.grace_period_seconds`. The process ends by then, also when a function
hangs.

## Routes

A function is enough. A controller groups routes that share a path or
components. Both use the same components.

<!-- code: tests/guide/src/routes.rs `[route]` -->
```rust
#[get("/orders/{id}")]
async fn find(orders: Arc<dyn Orders>, Path(id): Path<i64>) -> Result<Json<Order>> {
    Ok(Json(orders.get(&id).await?))
}
```

<!-- code: tests/guide/src/routes.rs `[controller]` -->
```rust
#[controller("/orders", authenticated)]
pub struct OrderController {
    service: Arc<OrderService>,
}

#[routes]
impl OrderController {
    /// Places an order.
    #[post("/")]
    async fn place(
        &self,
        Valid(order): Valid<Json<PlaceOrder>>,
    ) -> Result<Created<Order>, OrderError> {
        Ok(Created::new(self.service.place(order).await?))
    }
}
```

There is a macro for `get`, `post`, `put`, `patch`, `delete`, `head` and
`options`. An argument can be a component or anything that Axum can extract.
Two routes with the same method and path stop the build, and the message names
both places.

### Versions of an API

<!-- code: tests/guide/src/products.rs `[versions]` -->
```rust
#[controller("/api/{version}/products", version = 2)]
pub struct Products;

#[routes]
impl Products {
    #[get("/{id}")]
    async fn show(&self, Path(id): Path<u32>) -> Json<Product> {
        Json(Product { id, name: "Cup" })
    }

    #[version(1)]
    #[get("/{id}")]
    async fn show_old(&self, Path(id): Path<u32>) -> Json<u32> {
        Json(id)
    }
}
```

The version is part of the address: `show` answers `GET /api/v2/products/7`,
and `show_old` answers `GET /api/v1/products/7`. `server.versioning.by` is
`path`, the default, `header`, `query` or `media_type`.
`server.versioning.deprecated` lists old versions with a date. Answers to them
have the headers `Deprecation` and `Sunset`.

### Files

`Upload` is the body as a stream, `Multipart` is a form with files, and
`Download::file(path)` sends a file. None of them keeps the whole file in
memory: 1 GB needs about 1 MB. Allow large bodies for one route with
`#[limits(body = "2GB", timeout = "10m")]`.

Styles, scripts and pictures go in `static/`. They are part of the program and
answer under `/static`. `asset("app.css")` gives the address with a version, so a
browser keeps the file for a year and still gets a changed one at once.

### Web sockets and server-sent events

<!-- code: tests/guide/src/live.rs `[live]` -->
```rust
#[get("/chat")]
#[authenticated]
async fn chat(socket: Socket, user: CurrentUser) -> Response {
    let name = user.name().unwrap_or("somebody").to_owned();
    socket.open(move |mut connection| async move {
        while let Some(text) = connection.receive_text().await {
            connection.send_text(format!("{name}: {text}")).await?;
        }
        Ok(())
    })
}

#[get("/prices")]
#[public]
async fn prices(live: LiveEvents<Price>, shop: Arc<Shop>) -> Response {
    live.run(|sender| async move {
        loop {
            sender.send_json("price", &shop.next_price().await).await?;
        }
    })
}
```

`LiveEvents` without a type sends events of any kind. OpenAPI 3.1 has no words for
the events of a stream, and 3.2 has. `openapi.spec: 3.2` describes the type of
them; choose it when the programs that read your description know that version.

Both end when the application stops. A page on another site cannot open a socket,
unless its origin is in `server.cors.allowed_origins`. `#[scafra::test(server)]`
gives `app.socket("/chat")`.

The work knows `CurrentUser::current()` and `Tenant::current()` of the request
that opened it, and so does a stream of a gRPC answer. Both end when the login
runs out: the `exp` of a token, the end of a session or of an API key. A socket
that waits for the client is closed with code 1008, other work is stopped, and a
gRPC stream ends with `UNAUTHENTICATED`. The client signs in again and opens a
new one. `server.login_expiry: forget` keeps them open instead, without a user:
`CurrentUser::current()` is then `None`, and `#[authorize]` refuses.

### Limits

<!-- code: tests/guide/src/live.rs `[limits]` -->
```rust
#[post("/sign-in")]
#[public]
#[limits(rate = "5/1m")] // for each address
async fn sign_in() {}

#[get("/export")]
#[limits(rate = "100/1h", by = user)] // for each user, or a function of your own
async fn export() {}
```

A client that asks too often gets 429 with `Retry-After`. `server.rate_limit` is
for the whole application. The numbers are kept in each instance. `scafra-redis`
shares them with `redis.rate_limits: true`. Put your proxies in
`server.trusted_proxies`, or every client has the address of the proxy.

### Answers that are asked for again

<!-- code: tests/guide/src/repeated.rs `[repeated]` -->
```rust
use scafra::web::{ETag, IfMatch}; // not in the prelude

#[get("/teas/{id}")]
#[etag] // 304 when the client has it already
async fn find(teas: Arc<Teas>, Path(id): Path<i64>) -> Result<(ETag, Json<Tea>)> {
    let tea = teas.get(id).await?;
    Ok((ETag::version(tea.version), Json(tea)))
}

#[put("/teas/{id}")]
async fn change(
    teas: Arc<Teas>,
    Path(id): Path<i64>,
    seen: IfMatch,
    Json(tea): Json<Tea>,
) -> Result<Json<Tea>> {
    seen.check(&ETag::version(teas.get(id).await?.version))?; // 412 when it was changed
    Ok(Json(teas.save(tea).await?))
}

#[post("/payments")]
#[idempotent(keep = "24h", required)] // once for each `Idempotency-Key`
async fn pay() -> Created<&'static str> {
    Created::new("paid")
}
```

A call with the same `Idempotency-Key` gets the first answer again. With more than
one instance, `redis.idempotency: true` shares the answers.

### Layers

`#[layer(...)]` puts a Tower layer on a route or a controller, and
`#[scafra::main(layer = function)]` on the application. `#[router]` on a
function adds an ordinary Axum router. The security of the application applies
to it as well.

### Validation and errors

<!-- code: tests/guide/src/routes.rs `[errors]` -->
```rust
#[derive(Serialize, Deserialize, Validate, Schema)]
pub struct PlaceOrder {
    #[validate(email)]
    pub customer: String,
    #[validate(range(min = 1, max = 10_000_000))]
    pub total_cents: i64,
}

#[derive(Debug, Problem)]
pub enum OrderError {
    #[problem(status = 409, code = "order_closed", detail = "The order is closed.")]
    Closed,
    #[problem(from)]
    Data(DataError),
}
```

With `from`, `?` turns the other error into this one, and its own response is
sent. `transparent` does the latter only.

`Valid<...>` works around `Json`, `Query`, `Path` and `Form`, and reports every
invalid field at once. Other rules are `length`, `pattern`, `required`, `nested`
and `custom`. Errors are sent as `application/problem+json`. An internal error
only shows a trace id. Its text is written to the log at level `debug`, because
it can hold personal data.

## Pages and forms

`scafra add views` adds `scafra-views`, a page to begin with, and HTMX. The
compiler checks that a template uses fields that exist, and values are escaped.

<!-- code: tests/guide/src/pages.rs `[form]` -->
```rust
#[derive(Template)]
#[template(path = "new_order.html")]
struct NewOrderPage {
    form: Submitted<NewOrder>,
}

#[post("/desk")]
async fn create(desk: Arc<Desk>, form: Submitted<NewOrder>) -> Result<Response> {
    let order = match form.accept() {
        Ok(order) => order,
        // The same page, with what was written and an explanation at each field.
        Err(form) => return Ok(View(NewOrderPage { form }).invalid()),
    };
    desk.add(order).await?;
    Ok(Redirect::to("/desk").into_response())
}
```

<!-- code: tests/guide/templates/new_order.html `[field]` -->
```html
<input id="email" type="email" {{ form.field("email") }}>
{{ form.error_text("email") }}
<textarea id="note" {{ form.blank_field("note") }}>{{ form.text("note") }}</textarea>
```

`form.field` is for an `<input>` with its value. `form.blank_field` gives the same
without the value, for a `<textarea>`, a `<select>` or a password, which is never
sent back. `form.text` is what was written.

`Htmx` tells whether a request wants a part of the page. A part is a block of the
same template.

`scafra new shop --kind fullstack` makes a site with registration, login,
forgotten passwords, confirmed mail addresses and a code from a phone. All of its
code is yours to change.

## Mail

<!-- code: tests/guide/src/pages.rs `[mail]` -->
```rust
let page = WelcomeMail { name, link };
self.mailer
    .send(Mail::to(email).subject("Welcome").html(page))
    .await?;
```

`scafra add mail` adds `scafra-mail`. While you develop, mail is kept and shown in
the Dev UI. A test finds it in the `Outbox`. Production needs `SCAFRA_MAIL_URL`,
such as `smtp://user:password@smtp.example.com:587`, and does not start without.

## Databases

Select `postgres`, `mysql` or `sqlite`. In a debug build nothing else is needed:
Scafra starts the server in a container, or makes a file for SQLite. In a
release, set `SCAFRA_DATA_URL`. The framework opens the pool, adds it to `/ready`
and the metrics, and closes it.

<!-- code: tests/guide/src/data.rs `[entity]` -->
```rust
#[derive(Debug, Clone, Serialize, Deserialize, Schema, Entity)]
#[entity(table = "orders")]
pub struct Order {
    #[id]
    pub id: i64,
    pub customer: String,
}

#[repository]
pub trait Orders: Crud<Order, i64> {
    #[query("select * from orders where customer = :customer order by id")]
    async fn by_customer(&self, customer: &str, page: Page) -> Result<Slice<Order>, DataError>;

    #[query("delete from orders where customer = ''")]
    async fn delete_abandoned(&self) -> Result<u64, DataError>;

    #[query("insert into history (order_id) values (:order)")]
    async fn record(&self, order: i64) -> Result<(), DataError>;

    #[query("select customer, count(*) as orders from orders group by customer order by customer")]
    async fn totals(&self) -> Result<Vec<CustomerTotal>, DataError>;
}
```

`Crud` has `insert`, `find`, `get`, `update`, `delete`, `list` and `count`.
Values are always sent as parameters. A `:name` without an argument is a build
error.

A query that returns something other than whole rows, such as `totals` above,
reads into a type with `#[derive(Row)]`:

<!-- code: tests/guide/src/data.rs `[row]` -->
```rust
/// The answer of a query that is not a whole row of a table.
#[derive(Debug, Serialize, Schema, Row)]
pub struct CustomerTotal {
    pub customer: String,
    pub orders: i64,
}
```

`Page` says which part of a list to read, and a route takes it from the query:

<!-- code: tests/guide/src/data.rs `[page]` -->
```rust
/// `GET /orders?page=0&size=20`. Without them it is the first 20, and never
/// more than 100.
#[get("/orders")]
async fn list_orders(
    orders: Arc<dyn Orders>,
    Query(page): Query<Page>,
) -> Result<Json<Slice<Order>>> {
    Ok(Json(orders.list(page).await?))
}
```

`#[id]` is a key that the database chooses. With `#[id(assigned)]` the
application chooses it, for example a UUID. Add the feature `uuid` to `scafra`,
and the package `uuid = { version = "1", features = ["v4"] }` for `new_v4`:

<!-- code: tests/guide/src/data.rs `[assigned]` -->
```rust
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, Schema, Entity)]
#[entity(table = "tickets")]
pub struct Ticket {
    #[id(assigned)] // the application chooses it, not the database
    pub id: Uuid,
    pub title: String,
}

#[repository]
pub trait Tickets: Crud<Ticket, Uuid> {}

pub async fn open_ticket(tickets: &dyn Tickets, title: &str) -> Result<Ticket, DataError> {
    let ticket = Ticket {
        id: Uuid::new_v4(),
        title: title.to_owned(),
    };
    tickets.insert(ticket).await
}
```

The SQL is compared with the files in `migrations` when you build, without a
database. A table or a column that does not exist stops the build, and so does a
query that does not return what its type reads. `#[query(unchecked, "...")]`
skips the check.

`#[version]`, `#[created_at]`, `#[updated_at]`, `#[search]`, `#[belongs_to(T)]`,
`#[derive(DbEnum)]` and `Search<T>` are explained in
[the example](../tests/shop/src/orders.rs).

### More than one database

`data.databases.reporting.url` is a second one. A type tells them apart:

<!-- code: tests/guide/src/reports.rs `[reporting]` -->
```rust
pub struct Reporting;

#[provides]
#[qualifier(Reporting)]
pub async fn reporting(databases: Databases) -> Result<Db, DataError> {
    databases
        .open_with("reporting", &scafra::migrations!("reporting"))
        .await
}

#[repository(migrations = "reporting")]
#[qualifier(Reporting)]
pub trait Sales: Crud<Sale, i64> {
    #[query("select * from sales where total >= :least")]
    async fn large(&self, least: i64) -> Result<Vec<Sale>, DataError>;
}
```

### Transactions

The two forms do the same:

<table>
<tr><th><code>#[transactional]</code></th><th><code>Tx</code></th></tr>
<tr><td>

<!-- code: tests/guide/src/data.rs `[transactional]` -->
```rust
#[transactional]
pub async fn place(&self, order: Order) -> Result<Order, DataError> {
    let order = self.orders.insert(order).await?;
    self.orders.record(order.id).await?;
    Ok(order)
}
```

</td><td>

<!-- code: tests/guide/src/data.rs `[transaction]` -->
```rust
pub async fn place_by_hand(&self, order: Order) -> Result<Order, DataError> {
    let tx = self.db.begin().await?;
    let order = tx
        .scope(async {
            let order = self.orders.insert(order).await?;
            self.orders.record(order.id).await?;
            Ok::<_, DataError>(order)
        })
        .await?;
    tx.commit().await?;
    Ok(order)
}
```

</td></tr>
</table>

`Ok` commits. `Err`, a panic and a cancelled call roll back. With `Tx`,
dropping it without `commit` rolls back. A transactional method that calls
another one, also on the same type, takes part in the same transaction.

### Reading from a copy of the database

`data.replica_url` names a copy of the database. Only what you mark with
`#[transactional(read_only)]` reads from it, because a copy can be behind.
Everything else uses the main database, and so does a read-only function when
the copy does not answer.

### Customers that share the application

`data.tenants` keeps the rows of each customer apart:

```yaml
data:
  tenants:
    mode: row         # or schema (PostgreSQL), or database
    from: user        # or subdomain, or header behind a gateway that sets it
```

With `row`, an entity has a field with `#[tenant]`. The methods of `Crud` and
`Search` then only see the rows of the customer of the request. A `#[query]` for
such an entity has to use `:tenant`, or the build stops. Without a customer
nothing is found or saved: that is an error, not every row. `Tenant::scope` sets
the customer for work outside a request, and `Tenant::without` is for work on all
of them.

With `database`, a transaction belongs to one database. A message or a job that
is saved in the transaction of a customer is therefore refused, because those
tables are in the main database. `db.statement` always uses the main database.

### A database that exists

`scafra db import` reads a database and writes entities and repositories for its
tables. It changes nothing in the database. Types that have no equal in Rust are
listed.

### SeaORM

`scafra add seaorm` gives you `Orm`. Entities of SeaORM and repositories take part
in the same `#[transactional]`. SeaORM writes its own SQL, so `#[tenant]` does not
limit its rows.

### Migrations

Files such as `migrations/0001_create_orders.sql` are built into the program.
They run at startup in debug builds. In release builds, startup stops while
some are pending. Run them with `<application> migrate`, or set
`data.migrate: true`. The command also runs those of further databases. Several
instances can start at once: each migration runs one time.

`scafra db status`, `migrate`, `reset` and `seed` do the same during
development. A function with `#[seed]` fills the database with data. `reset` and
`seed` refuse a profile that is called `prod...`.

## Events

<!-- code: tests/guide/src/events.rs `[events]` -->
```rust
#[derive(Clone)]
pub struct OrderPlaced {
    pub id: i64,
}

#[service]
pub struct Checkout {
    events: Events,
}

impl Checkout {
    pub async fn finish(&self, id: i64) -> Result<()> {
        self.events.publish(OrderPlaced { id }).await?;
        Ok(())
    }
}

#[on_event]
async fn count(order: &OrderPlaced, tally: Arc<Tally>) -> Result<(), DataError> {
    tally.orders.fetch_max(order.id as u64, Ordering::Relaxed);
    Ok(())
}
```

A listener runs with the transaction of the publisher.
`#[on_event(after_commit)]` waits until the transaction is saved, and
`#[on_event(background)]` runs in a task of its own.

## Jobs

With the feature `jobs`, a function runs by the clock:

<!-- code: tests/guide/src/data.rs `[scheduled]` -->
```rust
#[scheduled(cron = "0 3 * * *", timezone = "Europe/Copenhagen", lock)]
async fn clean_up(orders: Arc<dyn Orders>) -> Result<(), DataError> {
    orders.delete_abandoned().await?;
    Ok(())
}

#[scheduled(every = "30s")] // from start to start
async fn look_for_mail() {}

#[scheduled(delay = "5m")] // from the end to the next start
async fn rest() {}
```

The compiler checks the expression and the time zone. When summer time begins, a
job in the missing hour runs right after it. When it ends, a job in the hour that
comes twice runs once.

| Option | Meaning |
| --- | --- |
| `lock` | One instance of the application runs it. They agree in the table `scafra_jobs`, which `migrate` makes. |
| `overlap = skip` | A run that is due while the last one works is dropped. `queue` runs it afterwards, and `parallel` at once. |
| `missed = once` | One run makes up for those that nobody could start. `skip` drops them, and `all` runs each. |
| `name`, `when` | Another name, and a setting that turns it on. |

An error or a panic is logged and counted, and the job runs again at its next
time. The configuration can change a schedule: `jobs.tasks.clean_up.cron`,
`jobs.tasks.clean_up.enabled`, and `jobs.timezone` for all of them. Inject `Jobs`
to see how they are doing, or to run one at once.

The clock stands still in tests:

<!-- code: tests/guide/src/tests.rs `[clock]` -->
```rust
#[scafra::test]
async fn abandoned_orders_are_deleted(app: TestApp) {
    app.advance(Duration::from_secs(24 * 3600)).await; // and waits for the jobs
    app.run_job("clean_up").await; // now, whatever the time is
}
```

`app.settle().await` waits for work that goes on after an answer, such as
`#[on_event(background)]`.

Inject `Clock` instead of calling `SystemTime::now()`, and your own code follows
the same clock.

## Work in the background

`Tasks::spawn` runs something once, and `Tasks::supervise` starts it again when
it fails. Both end with the application, within the time of the shutdown.

### Jobs that survive a restart

<!-- code: tests/guide/src/work.rs `[job]` -->
```rust
#[derive(Serialize, Deserialize)]
pub struct MakeReport {
    pub customer: i64,
}

#[job(retries = 5, timeout = "10m")]
async fn make_report(work: &MakeReport, tally: Arc<Tally>) -> Result<(), DataError> {
    tally
        .orders
        .fetch_max(work.customer as u64, Ordering::Relaxed);
    Ok(())
}

#[service]
pub struct Reports {
    queue: JobQueue,
}

impl Reports {
    pub async fn order(&self, customer: i64) -> Result<(), DataError> {
        self.queue.add(&MakeReport { customer }).await?;
        Ok(())
    }
}
```

`JobQueue` writes to a table in the main database. In a transaction, the job is saved with
the rest or not at all. When an instance disappears, another one takes its jobs
after half a minute, so a job can run twice. `add_with` takes a time and a
priority, `change` moves a waiting job, and `cancel` and `retry` do what they say.
The Dev UI shows the queue.

The text of the error is saved with a job that failed, so the error of a job is a
`std::error::Error`. `#[derive(Problem)]` only gives the answer of a route. When
the same type is the error of a job, derive `thiserror::Error` as well, with
`thiserror = "2"` in `Cargo.toml`:

<!-- code: tests/guide/src/work.rs `[job-error]` -->
```rust
#[derive(Serialize, Deserialize)]
pub struct CloseOrder {
    pub order: i64,
}

/// `Problem` gives the answer of a route, and `thiserror::Error` the text of a
/// job that failed.
#[derive(Debug, thiserror::Error, Problem)]
pub enum CloseError {
    #[error("the order is closed already")]
    #[problem(status = 409, code = "order_closed")]
    Closed,
    #[error(transparent)]
    #[problem(from)]
    Data(DataError),
}

#[job]
async fn close_order(work: &CloseOrder, tally: Arc<Tally>) -> Result<(), CloseError> {
    if tally.orders.load(Ordering::Relaxed) < work.order as u64 {
        return Err(CloseError::Closed);
    }
    Ok(())
}
```

### Jobs in a chain

A flow runs jobs one after the other, and several at a time in between:

<!-- code: tests/guide/src/work.rs `[flow]` -->
```rust
#[derive(Serialize, Deserialize)]
pub struct TellAccounting;

#[job]
async fn tell_accounting(_: &TellAccounting, tally: Arc<Tally>) {
    tally.orders.fetch_add(1000, Ordering::Relaxed);
}

/// A report for each customer, several at a time, and then one message.
#[post("/reports")]
#[roles("clerk")]
async fn report_all(queue: JobQueue, Json(customers): Json<Vec<i64>>) -> Result<String> {
    let reports = customers
        .into_iter()
        .map(|customer| MakeReport { customer });
    let flow = Flow::new("monthly reports")
        .then_all(reports.collect::<Vec<_>>())
        .then(&TellAccounting);
    Ok(queue.start_flow(flow).await?.to_string())
}
```

The next step begins when every job before it is done, on whichever instance has
time. `and` adds a job of another kind to a step, and `on_failure` a job that runs
when one is given up. The steps after it then wait, until `retry_flow` or the button
in the Dev UI starts the failed jobs again. `find_flow` says how far it is.

### A million rows

`scafra add batch` reads something large in chunks, and saves with each chunk how
far it is:

<!-- code: tests/office/src/prices.rs `[batch]` -->
```rust
#[job(retries = 100)]
async fn import_prices(
    import: &ImportPrices,
    batches: Batches,
    database: Db,
) -> Result<(), scafra_batch::BatchError> {
    let done = batches
        .batch("import prices", &import.file)
        .chunk(500)
        .skip(import.skip)
        .run(Csv::<Price>::file(&import.file), |rows| {
            let database = database.clone();
            async move { save(&database, &rows).await }
        })
        .await?;
    println!(
        "runs={} items={} skipped={}",
        done.runs, done.items, done.skipped
    );
    Ok(())
}
```

The rows and the place are saved in one transaction. When the process is killed, the
next run goes on after the last chunk, and no row is there twice. A test kills an
import of 1,000,000 rows two times and counts them afterwards. The key, here the
name of the file, says which run it is: one that is done does nothing when it is
asked for again.

`skip` is how many rows may fail. They are written to `scafra_batch_errors` with the
reason. Besides `Csv` there are `Lines`, `Pages` for a query, and `Source` for your
own. What the function sends to other systems is not part of the transaction.

## Feature flags

`scafra add flags` turns something on for some users, without a new version:

<!-- code: tests/office/src/checkout.rs `[flags]` -->
```rust
scafra_flags::flags! {
    /// The new page for paying.
    pub NEW_CHECKOUT: bool = false;
    /// How many items a cart can have.
    pub MOST_ITEMS: i64 = 100;
    /// The text on the button.
    pub BUY_BUTTON: &str = "Buy";
}

#[get("/checkout")]
#[public]
async fn checkout(flags: Flags) -> String {
    let page = if flags.is_on(&NEW_CHECKOUT) {
        "new"
    } else {
        "old"
    };
    let (most, button) = (flags.get(&MOST_ITEMS), flags.get(&BUY_BUTTON));
    format!("{page} {most} {button}")
}
```

The value in the code is for everybody until a rule says something else:

```yaml
flags:
  rules:
    new_checkout: { roles: [staff], percent: 10 }
```

Here the staff and one of ten other users have the new page, and a user stays in
while the percentage grows. Rules can also be for `users` and `tenants`, and have
`from` and `until`. They can be changed in the Dev UI, on the administration pages
and with `Flags::set`. With the feature `database`, every instance sees a change
within some seconds. Provide `Arc<dyn FlagSource>` to ask flagd, Unleash or
LaunchDarkly instead. We have not tested with those services.

## Messages between services

<!-- code: tests/guide/src/messages.rs `[messages]` -->
```rust
#[derive(Serialize, Deserialize, Message)]
#[message("orders.placed", key = id)]
pub struct OrderPlaced {
    pub id: i64,
    pub total: i64,
}

#[service]
pub struct Sender {
    messages: Messages,
}

impl Sender {
    #[transactional]
    pub async fn placed(&self, id: i64, total: i64) -> Result<(), DataError> {
        // Saved with the transaction, and sent after it.
        self.messages.send(&OrderPlaced { id, total }).await?;
        Ok(())
    }
}

#[on_message(concurrency = 4, retries = 5, once)]
async fn reserve(order: &OrderPlaced, reserved: Arc<Reserved>) -> Result<(), DataError> {
    reserved.total.fetch_add(order.total, Ordering::Relaxed);
    Ok(())
}
```

`scafra add kafka`, `nats` or `rabbitmq` chooses the broker. The code is the same,
and without a broker the messages stay in the process. With a database, a message
is saved in the same transaction and sent afterwards, so it is never lost. It can
come twice; `once` handles it one time. Messages with the same key keep their
order. A message that always fails goes to `<topic>.<group>.dead`, where the Dev
UI shows it. Nothing else has to wait for it.

Systems that are not made with Scafra often expect
[CloudEvents](https://cloudevents.io). The code stays as it is:

```yaml
messaging:
  format: cloudevents            # or cloudevents-structured, for one JSON document
  source: https://shop.example.com
```

The headers are those that Kafka and NATS have rules for. An application receives
all formats, whatever it sends itself, so services can change one after the other.
`received()` has what came with an event, such as `ce-type` and `ce-source`. Two
events from one source with the same id are the same message for `once`.

With the feature `asyncapi` of `scafra-messaging`, `scafra asyncapi export` writes
an [AsyncAPI](https://www.asyncapi.com) document with every topic, the fields of
the messages, and the functions that receive them. Add `Schema` to the types.

## Calls to other services

<!-- code: tests/guide/src/calls.rs `[client]` -->
```rust
#[http_client("payments")]
pub trait Payments {
    #[get("/payments/{id}")]
    async fn find(&self, id: i64) -> Result<Option<Json<Payment>>, ClientError>;
}
```

`scafra add client` adds `scafra-client`. `clients.payments.url` says where the
service is. Every call has a time limit, calls that can be repeated are tried
again, and a circuit breaker stops them when the service is down. The trace goes
on in the other service. In a test nothing leaves the process: `FakeHttp`
answers. `PublicWeb` is for an address that a user wrote. It never reaches a
server inside your network.

`scafra openapi client --from their-api.json` writes such a trait, and
`--language typescript` a client for a browser.

### Services that know each other

A service can show a certificate instead of a password, which is called mTLS.
The service that calls has:

```yaml
clients:
  payments:
    url: https://payments.shop.internal
    ca_file: /run/certificates/ca.crt
    identity_file: /run/certificates/orders.pem   # the certificate and its key
```

The service that answers needs the feature `tls`:

```yaml
server:
  tls:
    certificate: /run/certificates/payments.crt
    key: /run/certificates/payments.key
    client_ca: /run/certificates/ca.crt     # nobody else can connect
    client_certificates: required           # or optional, for a service with users too
security:
  enabled: true
  certificates:
    - name: spiffe://shop/orders            # an address or a host in the certificate
      roles: [bookkeeper]
```

`#[roles("bookkeeper")]` and `CurrentUser` then work as for a person. A certificate
whose name is not in the list is no login, whoever signed it. A request with a token
counts for the owner of the token. `ClientCertificate` as an argument has the names.
Both sides read the files again when they change, so certificates can be short-lived,
as those of SPIFFE and cert-manager are. Do not put a proxy that ends TLS in front:
the application would only see the certificate of the proxy.

### Failures that pass

These work on every async function that returns a `Result`:

<!-- code: tests/guide/src/prices.rs `[resilience]` -->
```rust
#[retry(attempts = 4, delay = "200ms", when = PriceError::is_temporary)]
#[circuit_breaker(failures = 5, open = "30s")]
#[concurrency(20)]
#[fallback(last_known)]
pub async fn price(&self, item: ItemId) -> Result<Price, PriceError> {
    self.supplier.ask(item).await
}

async fn last_known(&self, item: ItemId, _: PriceError) -> Result<Price, PriceError> {
    Ok(Price { item, cents: 100 })
}
```

The error of a function with a circuit breaker or a limit is made from
`scafra::resilience::Rejected`. Write it with `"{0}"`, not `transparent`, so that
it stays among the sources: a function with `#[on_message]` that meets an open
circuit then waits for it instead of using its attempts.

<!-- code: tests/guide/src/prices.rs `pub enum PriceError` -->
```rust
#[derive(Debug, thiserror::Error)]
pub enum PriceError {
    #[error("the shop is closed")]
    Closed,
    #[error("there is no price")]
    Unknown,
    #[error("{0}")]
    Rejected(#[from] Rejected),
}
```

## Caches

The attributes are in the crate `scafra-cache`:

<!-- code: tests/guide/src/prices.rs `use scafra_cache` -->
```rust
use scafra_cache::{cache_evict, cached};
```

<!-- code: tests/guide/src/prices.rs `[cache]` -->
```rust
#[cached("prices", key = item)]
pub async fn price(&self, item: ItemId) -> Result<Price, PriceError> {
    self.prices.price(item).await
}

#[cache_evict("prices", key = price.item)]
pub async fn change(&self, price: Price) -> Result<(), PriceError> {
    self.prices.price(price.item).await.map(drop)
}
```

`scafra add cache` keeps values in the process, and with `cache.store: redis` for
all instances. Only `Ok` is kept. Callers who ask at the same time wait for one
calculation. What a transaction changes is removed after the commit.

With `cache.store: layered`, values are in Redis and for a short time in each
instance too. What is asked for often is then answered without the network. A
change in one instance removes the value in the others at once. If that message is
lost, the value is old for `cache.local_ttl_seconds` at most, which is 30.

## Files in a store

`scafra add storage` gives you `Storage` for a directory, S3, Azure or Google
Cloud. `storage.receive(&path, upload)` and `storage.download(&path)` never hold a
whole file in memory. `storage.url` chooses the place, and each test has an empty
one.

## Live messages and notifications

`scafra add channels` sends messages to open pages. A `ChannelRule` says who may
follow a channel, and a channel without a rule cannot be followed. A page needs
no library: `new EventSource("/channels?follow=me&follow=orders/7")`.

`scafra add notifications` sends one message by mail, to an inbox in the database,
to a webhook and live. Each way is tried again by itself.

## gRPC

`scafra add grpc` puts services of tonic on the same port as the other routes, with
the same login, traces and metrics. `scafra-grpc-build` builds `.proto` files
without `protoc`.

## GraphQL

`scafra add graphql` answers at `/graphql` with
[`async-graphql`](https://async-graphql.github.io/async-graphql/en/). The root of
the schema is a component, so its fields are there in every resolver:

<!-- code: tests/guide/src/library.rs `[graphql]` -->
```rust
#[service]
pub struct Queries {
    books: Arc<dyn Books>,
}

#[Object]
impl Queries {
    /// Finds a book.
    #[graphql(guard = "HasRole(\"clerk\")")]
    async fn book(&self, id: i64) -> Answer<Book> {
        Ok(self.books.get(&id).await?)
    }
}

#[provides]
pub fn graphql(queries: Arc<Queries>) -> GraphQl {
    GraphQl::new(Schema::build(queries, EmptyMutation, EmptySubscription))
}
```

The user, the tenant and the transaction are those of a route, and an error has
the same `code`. Subscriptions run over a web socket or server-sent events. A
query can be 15 levels deep and have 500 fields, unless `graphql.depth` and
`graphql.complexity` say otherwise.

## Languages

`scafra add languages` answers in the language that the browser asks for. The
messages are files in the format [Fluent](https://projectfluent.org), one for each
language:

<!-- code: tests/guide/locales/en.ftl `[basket]` -->
```ftl
basket = { $count ->
    [one] One thing in your basket
   *[other] { $count } things in your basket
}
error-order-closed = The order is closed
    .detail = Make a new one instead.
```

<!-- code: tests/guide/src/languages.rs `[basket]` -->
```rust
#[provides]
pub fn languages() -> Result<Languages, LanguageError> {
    Languages::new([("en", include_str!("../locales/en.ftl"))])
}

#[get("/basket")]
async fn basket(words: Words, baskets: Arc<Baskets>) -> Result<String> {
    Ok(words.text("basket", [("count", baskets.size().await?)]))
}
```

Errors need no code: an answer with the code `order_closed` gets its title from
`error-order-closed`, and `code` stays the same for programs. Those of the
framework, and of `#[validate]` in requests and forms, are there in eight
languages. The application does not start when a message is missing in one
language.

## AI agents

`scafra add mcp` lets an assistant such as Claude call functions that you choose,
with the Model Context Protocol. It connects to `/mcp`:

<!-- code: tests/guide/src/agents.rs `[tool]` -->
```rust
/// Finds an order by its number.
#[tool(read_only)]
async fn find_order(input: &OrderNumber, orders: Arc<dyn Orders>) -> Result<Json<Order>> {
    Ok(Json(orders.get(&input.number).await?))
}
```

The comment tells the agent what the tool is for. The input is checked like that
of a route. A tool runs as the user who signed in, so `roles("admin")`,
`#[authorize(...)]`, tenants and the audit log work as elsewhere, and an agent
does not see a tool that its user may not call.

## Language models

`scafra add ai` calls Claude, OpenAI, or a server that speaks like OpenAI, such as
Ollama on your own computer. Set `ai.provider`, `ai.model` and `SCAFRA_AI_API_KEY`:

<!-- code: tests/office/src/questions.rs `[ask]` -->
```rust
/// Answers from the handbook and with the tools of the user.
#[post("/questions")]
async fn ask(
    ai: Ai,
    documents: Documents,
    tools: Tools,
    Json(question): Json<Question>,
) -> Result<String> {
    let found = documents.search("handbook", &question.text, 2).await?;
    let answer = ai
        .prompt(question.text)
        .system("Answer briefly, and only from the documents and the tools.")
        .documents(&found)
        .tools(&tools)
        .send()
        .await?;
    Ok(answer.text)
}
```

The model may use the tools with `read_only` that this user may call. One that
changes something is offered only when you name it with `allow`. Leave that out
when strangers have written a part of the prompt, because a model can be misled by
what it reads.

`read` gives a value instead of a text. The model gets the schema with your
comments, and the value is checked with `#[validate]`:

<!-- code: tests/office/src/questions.rs `[read]` -->
```rust
/// What a customer thinks.
#[derive(Debug, PartialEq, Serialize, Deserialize, Schema, Validate)]
pub struct Opinion {
    /// 1 is angry and 5 is happy.
    #[validate(range(min = 1, max = 5))]
    pub mood: u8,
    /// Their name, if they say it.
    pub name: Option<String>,
}
```

```rust
let opinion: Opinion = ai.prompt(review.text).read().await?;
```

`stream` gives the text while it is written, and `file` adds a picture or a PDF.
`Answer::conversation` has what was said, for the next question. Each call has
limits for time, length and steps, and prompts are never in the log. In
`#[scafra::test]` nothing is called: `FakeAi` answers, and remembers what was asked.
We have tested against servers that imitate the providers, and not with a paid key.

### Search by meaning

With the feature `documents`, `Documents` keeps texts in the main database, and
`search` finds the parts that mean the same as a question. The texts of a tenant are
found by that tenant only. It needs `ai.embeddings`, a server that turns texts into
vectors.

For a table of your own, `Vector` is the type of a column with `pgvector`:

<!-- code: tests/search/src/products.rs `[nearest]` -->
```rust
#[repository]
pub trait Products: Crud<Product, i64> {
    #[query("select * from products order by embedding <=> :place limit :count")]
    async fn nearest(&self, place: &Vector, count: i64) -> Result<Vec<Product>, DataError>;
}

#[get("/products")]
async fn find(ai: Ai, products: Arc<dyn Products>, Query(text): Query<Text>) -> Result<String> {
    let place = Vector::from(ai.embed_one(text.text).await?);
    let found = products.nearest(&place, 2).await?;
    let names = found.into_iter().map(|product| product.name);
    Ok(names.collect::<Vec<_>>().join(", "))
}
```

Without `pgvector` the application reads every vector and compares them, in any
database. That is exact, and gets slower with each document. Set
`ai.documents.pgvector: true` before there are many:

| Parts | Compared by the application | With `pgvector` |
|---:|---:|---:|
| 1,000 | 35 ms | 11 ms |
| 10,000 | 362 ms | 5 ms |
| 50,000 | 2,255 ms | 7 ms |

One search at a time for the 5 nearest of vectors with 1,536 numbers, in a release
build with PostgreSQL 16 on the same computer with 4 cores. The vectors are random.
`pgvector` looks in an index and can miss a part that the application would find, and
the index takes time to build: here 40,000 more parts took 13 minutes.

## In front of an old system

`scafra add proxy` sends each request that no route takes to `proxy.url`. Write a
route, and only that method and address moves to Scafra. The old system gets the
signed-in user as a signed token. `scafra generate from-openapi old.yaml` writes
the routes and the types from a description of the old system, and
`scafra db import` reads its tables. [Moving from another framework](guides/README.md)
shows the whole way.

## Configuration

A later source replaces an earlier one: defaults, `application.yaml`,
`application-<profile>.yaml`, environment, explicit values in code.
`SCAFRA_PROFILE` chooses the profile. `SCAFRA_SERVER_PORT` sets `server.port`.

<!-- code: tests/guide/src/settings.rs `[mail-settings]` -->
```rust
#[derive(Debug, Default, Serialize, Deserialize, Config)]
#[config(prefix = "post")]
pub struct PostSettings {
    #[config(required)]
    pub sender: String,
    pub password: Secret,
}
```

A component gets it as `Settings<PostSettings>`. `Secret` shows a placeholder
in logs and in every other output. All mistakes are listed together, with the
key, where the value came from and what was expected. The values are not shown.
`#[validate(...)]` on a field works as in a body.

### Settings that change while the application runs

<!-- code: tests/guide/src/settings.rs `[live-settings]` -->
```rust
#[derive(Debug, Default, Clone, Serialize, Deserialize, Config)]
#[config(prefix = "queue")]
pub struct QueueSettings {
    /// How many people work at the desk.
    #[validate(range(min = 1, max = 50))]
    pub desks: u32,
}

#[service]
pub struct WaitingTime {
    settings: LiveSettings<QueueSettings>,
}

impl WaitingTime {
    pub fn minutes(&self, people: u32) -> u32 {
        people * 5 / self.settings.now().desks
    }
}
```

`now()` gives the values of the moment, and `on_change()` waits for new ones. With
`configuration.reload_seconds: 10` the files are read again every ten seconds, as
Kubernetes changes them, and `POST /actuator/configuration/reload` does it at once.
`logging.level` changes too. When one value is wrong, nothing changes, and the log
says why. `Settings<T>` never changes: the answer lists what needs a restart.

### Settings from other places

```yaml
scafra:
  import:
    - folder:/etc/shop/secrets          # a file for each setting, as in Kubernetes
    - vault:secret/data/shop            # scafra add vault
    - aws-secret:shop/production        # scafra add aws
    - aws-parameters:/shop/production/
    - azure-secrets:my-vault            # scafra add azure
    - google-secret:my-project/shop     # scafra add google
    - optional:local.yaml
```

Later ones win. The environment wins over all of them. An application does not
start when a place that is not `optional:` cannot be read. Azure and Google Cloud
have no library: mount their secrets as files, and use `folder:`.

## Security

With `security.enabled: true` every route needs a signed-in user unless it is
opened with `#[public]`, or listed in `security.permit_all`. `#[authenticated]`,
`#[roles("clerk")]` and `#[scopes("orders:write")]` work on functions,
controllers and routes. `CurrentUser` is an extractor. See
[security](security.md) for Basic, bearer token and JWT.

`#[authorize]` is a rule in a function, for a route or for a method of a service.
It sees the user and the arguments:

<!-- code: tests/guide/src/documents.rs `[authorize]` -->
```rust
fn can_edit(user: &CurrentUser, document: &Document) -> bool {
    user.has_role("editor") || user.name() == Some(&document.owner)
}

impl Documents {
    #[authorize(can_edit(document))]
    pub async fn write(&self, document: Document, text: String) -> Result<Document> {
        Ok(Document { text, ..document })
    }
}
```

`scafra explain security` lists every route with who can use it. With
`--fail-on-open` it fails in CI when a route is open that is not on your list.

### Logins in a cookie

`scafra add sessions` adds `scafra-session`:

<!-- code: tests/guide/src/pages.rs `[login]` -->
```rust
#[post("/login")]
#[public]
#[limits(rate = "10/1m")]
async fn login(session: Session, users: Arc<Users>, form: Submitted<Login>) -> Result<Response> {
    let user = users.check(form).await?;
    session.login(CurrentUser::new(user.id.to_string()).with_roles(user.roles))?;
    Ok(Redirect::to("/").into_response())
}
```

The browser gets a random secret, and the store only has a fingerprint of it. A
request that changes something must come from a page of the application, so forms
need no token against forgery. With a database, sessions are in the table
`scafra_sessions`. `redis.sessions: true` keeps them in Redis.
`Sessions::end_all` signs a person out everywhere.

### Login at an identity provider

`scafra add oidc` adds `scafra-security-oidc`. Set `oidc.issuer`, `oidc.client_id`
and `SCAFRA_OIDC_CLIENT_SECRET`, and send people to `/login/oidc`. It is the
authorization code flow with PKCE, and it is tested with Keycloak.

### Login with a company account

`scafra add ldap` signs people in with their password in Active Directory, OpenLDAP
or another directory. `/login/ldap` has a page for it, and `ldap.roles` says which
group gives which role:

```yaml
ldap:
  kind: active_directory
  urls: [ldaps://dc1.example.com, ldaps://dc2.example.com]
  base: dc=example,dc=com
  bind_dn: cn=shop,ou=services,dc=example,dc=com # SCAFRA_LDAP_BIND_PASSWORD
  roles:
    clerk: [Shop staff, Warehouse]
```

`scafra add saml` sends people to the login page of their company with SAML 2.0.
Give the provider the address `/login/saml/metadata`:

```yaml
saml:
  address: https://shop.example.com
  metadata: https://login.example.com/federationmetadata.xml
  name_attribute: email
  roles_attribute: groups
  roles:
    clerk: [shop-staff]
```

Without a server in the configuration, a debug build starts OpenLDAP or Keycloak in
a container, with the users in `ldap.dev_users` or `saml.dev_users`. LDAP is tested
with OpenLDAP and with Samba as a domain controller for Active Directory, and SAML
with Keycloak. Encrypted assertions, signed requests, logins that begin at the
provider and single logout are not there. Use OIDC when the provider has both.

### Users with a password

The feature `accounts` has `Passwords`, which hashes with Argon2id and tells when a
password should be hashed again with stronger settings, `totp` for codes from a
phone, and `tokens` for links in mail. The starter `fullstack` uses all of them.

### Keys for programs

`scafra add api-keys` gives you `ApiKeys`. A key belongs to a user, has scopes and
ends at a time. The database has its fingerprint only.

### Passkeys

`scafra add passkeys` gives you `Passkeys`: `begin_registration`,
`finish_registration`, `begin_login` and `finish_login`. The browser does the rest.
Set `passkeys.domain` before the first user registers, because the keys are lost
when it changes.

### Audit log

Logins, refusals and changes made in the actuator are logged with the target
`scafra::audit`. `security.audit.database: true` also puts them in the table
`scafra_audit`. Inject `Audit` to add your own:
`audit.record(AuditEvent::new("order_refunded").user(&user).target("order 7")).await`.

## Operations

`actuator.endpoints` lists what is published: `health`, `live`, `ready`, `info`
and `metrics`. A database that is down turns `/ready` to 503 and leaves `/live`
at 200. `/info` has the name, version and commit of the application, and when it
was built. Set `SCAFRA_BUILD_COMMIT` where there is no `.git`, for example in a
container. `/health/started` belongs to `live`. It answers when every `on_start`
function has finished, because the server accepts no connections before that.
Use it for the startup probe in Kubernetes.

`actuator.port` puts all of it on a port of its own, which can stay inside a
private network. On the port of the application, `/metrics` and the reports need
the role in `actuator.role` or the token in `actuator.security`.

The reports are at `/actuator/<name>`: `components`, `conditions`,
`configuration` with the source of each value and without secrets, `startup` with
the time of each component, `routes`, `migrations`, `jobs` and `loggers`. The level
of the log can be changed while the application runs:

```sh
curl -X POST localhost:9000/actuator/loggers/set -d '{"filter": "info,shop::orders=debug"}' \
  -H 'content-type: application/json'
```

`logging.format: json` writes one JSON object per line. Both formats have the
trace id, which is also in the `x-request-id` header and in every error.

The API description is at `/openapi.json` and a page to try it is at `/docs`.
They are published in debug builds only, unless `openapi.enabled` says
otherwise.

### Administration pages

`scafra add admin` gives the people who run the application pages at `/admin` for
its data, its jobs and its flags, also in production:

<!-- code: tests/office/src/expenses.rs `[admin]` -->
```rust
#[provides]
pub fn admin(people: Arc<dyn People>, expenses: Arc<dyn Expenses>) -> Admin {
    let payer = Arc::clone(&expenses);
    Admin::new()
        .with(Resource::new("people", people).without_delete())
        .with(
            Resource::new("expenses", expenses)
                .columns(["id", "person_id", "purpose", "amount", "kind"])
                .validated()
                .editable_by(["clerk"])
                .deletable_by(["owner"])
                .action("pay", "Pay out", move |expense: Expense| {
                    let expenses = Arc::clone(&payer);
                    async move {
                        if expense.paid {
                            return Err(AdminError::Refused("It is paid already.".to_owned()));
                        }
                        expenses.pay(expense.id).await?;
                        Ok(format!("{} is paid out.", expense.purpose))
                    }
                }),
        )
}
```

The lists have search, order and pages, and the forms follow the types of the
entity. The role `admin` may do everything, `admin.viewer_role` sees it, and a
resource can name roles of its own. Each change is in the audit log. Fields with
`password`, `secret`, `token` or `hash` in the name are not shown. The pages need no
script in the browser, and do not start without `security.enabled`.

### Measurements

Requests, connections to the database, jobs and calls to other services are
measured already. Your own are typed:

<!-- code: tests/guide/src/metrics.rs `[metrics]` -->
```rust
#[derive(Labels)]
enum Channel {
    Shop,
    Web,
}

#[service]
pub struct Till {
    meter: Meter,
}

impl Till {
    #[timed] // a histogram for each function
    #[counted("sales.made")] // with the outcome `ok` or `error`
    pub async fn sell(&self, sale: NewSale, online: bool) -> Result<u64> {
        let amount = self
            .meter
            .counter::<Channel>("sales.amount", "What was sold.");
        amount.add(
            sale.total,
            if online { Channel::Web } else { Channel::Shop },
        );
        Ok(sale.total)
    }
}
```

A label is an enum, a `bool`, or a struct of them. Text is not a label, so a name
can never give a new series for each customer.

### OpenTelemetry

`scafra add telemetry` sends logs, metrics and traces to a collector with OTLP.
Each request has a trace with its statements and jobs, and `traceparent` from a
caller is followed. `OTEL_EXPORTER_OTLP_ENDPOINT` and `OTEL_SERVICE_NAME` work.

### HTTPS

With the feature `tls`:

```yaml
server:
  tls:
    certificate: /run/secrets/tls.crt
    key: /run/secrets/tls.key
```

The files are read again when they change, and new connections get the new
certificate. A new certificate that cannot be used is logged, and the old one
stays. `client_ca` is for [services that know each
other](#services-that-know-each-other).

#### HTTP/3

An experiment, because the library for the protocol has not reached 1.0. With the
feature `http3` and `server.tls.http3: true`, the application answers with HTTP/3 on
the same port over UDP, and tells browsers so. Open the port for UDP too, and set
`http3_public_port` when clients see another port. Everything works as before: the
routes, the login and the limits are the same. WebSockets stay on HTTP/1.

### An image

`scafra package` builds a small image for containers. It has the program and its
settings, no shell, and a user without rights. It also runs with a file system
that is read-only. `scafra package --write` gives you the Dockerfile.

### Kubernetes

`scafra kubernetes --image registry.example.com/shop:1.0` writes a deployment, a
service and a budget for interruptions, from the settings for production: the
port, the probes and the time for the shutdown. When migrations have to run
before the application, it adds a container that does. Secrets are not in the
file.

## The Dev UI

With the feature `devui`, `http://localhost:8080/_scafra` shows the latest requests
with their statements and warns about a statement that runs once for each row. It
also has components, configuration, routes, jobs, migrations and mail. It answers
only your own computer, and a release build does not have it.

## Tests

`scafra add test` prepares a project for them.

<!-- code: tests/guide/src/tests.rs `[test]` -->
```rust
struct FakeOrders;

impl Orders for FakeOrders {
    fn count(&self) -> usize {
        41
    }
}

fn fake_orders() -> Arc<dyn Orders> {
    Arc::new(FakeOrders)
}

#[scafra::test(replace(fake_orders))]
async fn a_report_has_the_number_of_orders(report: Arc<OrderReport>) {
    assert_eq!(report.text(), "ada: 41 orders, 3 places free");
}

#[scafra::test]
async fn only_known_people_order(app: TestApp) {
    let order = PlaceOrder {
        customer: "ada@example.com".into(),
        total_cents: 500,
    };
    app.post("/orders").json(&order).await.assert_status(401);
    app.as_user("ada")
        .post("/orders")
        .json(&order)
        .await
        .assert_status(201);
}
```

A test takes `app: TestApp`, components as another component would take them, or
both. A component that only tests ask for is made for them, and is not part of the
program. `#[qualifier(Primary)]` works on these arguments too.

The whole application runs in memory with the profile `test`. A replaced
component is not created, and neither is what only it needed. A replacement of
a type that nothing uses is a build error. `config("key" = value)` changes a
setting for one test.

Every test gets a new database, also when 100 of them run at the same time.
Scafra starts the server in a container. `SCAFRA_TEST_DATABASE_URL` names
another one.

`app.browser()` keeps cookies as a browser does, and `form` sends a form.

`app.with_contract()` compares every answer with the OpenAPI document. A status, a
field or a type that is not in it makes the test fail. `SCAFRA_TEST_CONTRACT=true`
does that for every test.

`scafra test --watch` waits for changes, and runs only the test programs that
depend on what was changed.

`#[scafra::test(server)]` uses a real port, and `app.address()` is its address.
`SCAFRA_TEST_SERVER=true` does that for every test.

## Programs without a web server

<!-- code: tests/worker/src/main.rs `async fn main` -->
```rust
/// Uses the same components as a web application would.
#[scafra::main(worker)]
async fn main(jobs: Arc<Jobs>) -> Result<(), std::io::Error> {
    jobs.run().await
}
```

It has the same components, configuration, hooks and shutdown. An error ends
the process with code 1. At a stop signal, `main` is dropped at its next
`await`.

A command line tool is the same with `cli`. Its log goes to the standard error
and starts at `warn`, and an error is printed for the person who runs it:

<!-- code: crates/scafra-cli/templates/cli/main.rs.txt `async fn main` -->
```rust
/// Components are injected. An error ends the program with the code 1.
#[scafra::main(cli)]
async fn main(greeter: Arc<Greeter>) -> Result<()> {
    let arguments = Arguments::parse_from(scafra::arguments());
    for _ in 0..arguments.times {
        println!("{}", greeter.greet(&arguments.name));
    }
    Ok(())
}
```

`scafra new my-tool --kind cli` and `--kind worker` make a project.

## The `scafra` command

| Command | Does |
| --- | --- |
| `new` | Makes a project. `--frontend react` or `vue` adds pages with types from the API |
| `catalog` | Lists [what `add` can add](catalogue.md) |
| `test` | Runs the tests. `--watch` runs those that a change affects |
| `dev` | Runs it, and builds it again when a file changes. Errors in the build are shown in the browser |
| `dev --hot` | An experiment: new code goes into the running application, see below |
| `add redis` | Adds a part of Scafra: dependency, settings and example |
| `add github-actions`, `gitlab-ci` | Checks for each push. `new` writes them for GitHub, or what `--ci` says |
| `generate resource product name:string price:i64` | Table, repository, routes, migration and test |
| `generate resource ... --html` | Pages with a list and a form too |
| `generate from-openapi old.yaml` | Routes and types from the description of another system |
| `generate service`, `repository`, `job`, `migration`, `test` | One of them |
| `explain` | Shows what belongs together, and why. Also `explain SCF0101`, `conditions`, `config`, `security`, `modules`, the name of a component, and `startup` with the time of each |
| `expand` | Prints the generated code |
| `db` | `status`, `migrate`, `reset`, `seed`, and `import` for a database that exists |
| `services` | Lists and stops the containers for development |
| `config schema` | Writes a JSON Schema for editors |
| `openapi export` | Writes the API description without starting the server |
| `openapi client` | Writes a client in TypeScript or Rust |
| `openapi diff openapi.json` | Fails when a change breaks programs that use the API, such as a field that was removed |
| `asyncapi export` | Writes a description of the topics and the messages |
| `package` | Builds an image |
| `kubernetes` | Writes what a cluster needs |
| `upgrade` | Moves the application to a new version: makes the simple changes and lists the others |
| `doctor` | Checks the tools and the project. Every problem has a command that fixes it |

Every error of the framework has a code, such as `SCF0101`.
Commands that show something have `--json`.
[All of them](error-codes.md) are explained.

### New code without a restart

An experiment. `scafra dev --hot` changes the functions in the application while it
runs, so logins, caches and connections stay. It took 0.6 to 0.8 seconds in a small
application. It uses [Subsecond](https://docs.rs/subsecond) from the Dioxus project,
and needs the feature `hotpatch` and their tool:

```sh
cargo install dioxus-cli --version 0.7.9 --locked
cargo add scafra --features hotpatch
scafra dev --hot
```

It works for the code inside routes, and for what they call in the same package.
Start it again after a change of a route, an argument, a field or a component, and
after a change in another package of the workspace. A struct that has other fields
than before can stop the application. A release build has nothing of this in it.

## See the generated code

`scafra expand` prints the code that connects the application, formatted and
with a reference to the source of each part.
