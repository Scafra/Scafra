# Error codes

`scafra explain SCF0101` shows one of these in the terminal.

## SCF0100 The application could not be put together

Scafra reads the source files and the modules in `#[scafra::main(modules(...))]`
while the application is compiled, and something there could not be used. The
text of the error says what and where.

`scafra doctor` checks the project, and `cargo clean` removes files from an
older version of Scafra.

## SCF0101 Nothing provides a type

A component asks for a type that no part of the application makes.

```rust
#[service]
pub struct Checkout {
    clock: Arc<Clock>, // nothing makes a Clock
}
```

Do one of these:

- Write `#[service]` on `Clock` when it is yours.
- Return it from a public function with `#[provides]` when it comes from another
  crate, or needs work to make.
- Name the library in `#[scafra::main(modules(the_library))]` when a library
  provides it.
- Write `Option<Arc<Clock>>` when the component can do without it.

## SCF0102 Several components fit

Two or more components implement the trait that is asked for, and Scafra does
not guess.

- Separate them with `#[qualifier(Fast)]` on the component and on the field.
- Let the configuration choose: `#[service(when = "mail.kind = smtp")]` on one
  and `#[service(default)]` on the other.
- Ask for all of them: `Vec<Arc<dyn Channel>>`.

## SCF0103 A type is provided twice

Two providers return the same type. Remove one, mark one as
`#[provides(default)]` so the other replaces it, or separate them with
`#[qualifier(...)]`.

## SCF0104 Components need each other in a circle

`A` needs `B`, and `B` needs `A`, so neither can be made first. The error shows
the circle.

Usually the part that both need should be a component of its own. Otherwise
write `Lazy<B>` in one of them: it is made at the first use.

## SCF0105 A component would keep something from one request

A component with `scope = request` lives as long as one request. A component
that lives longer cannot hold it, because the next request would see it.

Take it as an argument in the route, `user: Scoped<Basket>`, and pass it to the
method that needs it.

## SCF0106 A component must be shared

Several components use the value, or the application closes it at the end. Write
`Arc<T>` instead of `T` where it is injected.

## SCF0107 A component is not public

Scafra writes code in a module of its own, which can only use public items.
Write `pub` on the item, and on the modules it is in, or `pub(crate)`.

## SCF0109 Two ways to live do not fit together

`Lazy`, `scope = transient`, a condition and a list each decide when a
component is made. The error says which two cannot be combined for this
component.

## SCF0110 The type of a generic component is not known

A provider with a type parameter must mention it in the type it returns, and a
generic component may not need a larger version of itself each time.

## SCF0111 A condition is not written correctly

`when` compares one setting:

```rust
#[service(when = "mail.enabled")]       // is true
#[service(when = "!mail.enabled")]      // is not true
#[service(when = "mail.kind = smtp")]   // has this value
```

## SCF0112 A library cannot be used as a module

The library must call `scafra::module!();` in its `lib.rs`, be built with the
same version of Scafra, and export only services, providers and controllers.

## SCF0120 Two routes answer the same requests

The method and the path are the same. `/orders/{id}` and `/orders/{order}` are
the same path. Change one of them, or give them `#[version(1)]` and
`#[version(2)]`.

Routes with different methods, such as `GET /orders/{id}` and
`DELETE /orders/{order}`, must use one name for the same part of the address.

When one of them is `scafra-actuator`, it has the path for an endpoint in
`actuator.endpoints`, such as `/health`. Remove your own route, leave the
endpoint out of `actuator.endpoints`, or serve them on `actuator.port`.
`scafra new --kind service` wrote `src/main/controllers/health_controller.rs`;
`scafra add actuator` removes it when it is unchanged.

## SCF0130 The inside of another module is used

A module with `scafra::boundary!()` shares what it declares or re-exports
itself. Its submodules are internal.

```rust
// src/stock.rs
scafra::boundary!();
pub mod shelf;
pub use shelf::Shelves; // others write crate::stock::Shelves
```

Use what the module shares, re-export one more item in it, or open a submodule
with `scafra::boundary!(shelf);`.

## SCF0201 A component is not written correctly

`#[service]` and `#[component]` belong on a struct whose fields are injected:

```rust
#[service]
pub struct Checkout {
    orders: Arc<dyn Orders>,
    #[state]
    counter: AtomicU64, // made with Default, not injected
}
```

They accept `scope = request`, `scope = transient`, `when = "..."`, `default`,
`order = 1` and `keep`.

## SCF0202 A provider is not written correctly

`#[provides]` belongs on a public function that returns the value. It can be
async, take other components as arguments, and return a `Result`.

```rust
#[provides]
pub fn clock() -> Clock { Clock::system() }
```

## SCF0203 A qualifier is not written correctly

A qualifier is a type: `pub struct Fast;` and `#[qualifier(Fast)]`. Write it on
the component, and on the field or argument that wants it.

## SCF0204 The start of the program or a test is not written correctly

`#[scafra::main]` belongs on `async fn main()`. It accepts `worker`, `cli`,
`modules(...)`, `layer = function` and `config_loader = function`.

`#[scafra::test]` belongs on an async function. It takes `app: TestApp`,
components such as `orders: Arc<dyn Orders>`, or both. It accepts `replace(...)`,
`config("key" = "value")` and `server`.

## SCF0205 A function that Scafra calls is not written correctly

`#[on_start]`, `#[on_ready]`, `#[on_shutdown]`, `#[on_event]` and `#[seed]`
belong on functions whose arguments are components. The first argument of
`#[on_event]` is the event: `order: &OrderPlaced`.

## SCF0206 A logger is not written correctly

`#[logger]` belongs on a struct with a `level` field or on a function that
returns one. See the guide about logging.

## SCF0207 A scheduled job is not written correctly

A job is an async function whose arguments are components, with one schedule:

    #[scheduled(cron = "0 3 * * *", timezone = "Europe/Copenhagen", lock)]
    #[scheduled(every = "30s")]
    #[scheduled(delay = "5m")]

The five fields of cron are minute, hour, day of month, month and day of week.
Names of time zones are those of the IANA database. Jobs need the Cargo feature
`jobs`: `scafra add jobs`.

## SCF0208 A measurement is not written correctly

`#[timed]` and `#[counted]` take no option, or a name such as
`#[timed("shop.import.duration")]`. `#[derive(Labels)]` belongs on an enum
without fields, or on a struct whose fields are `bool` or such enums. Text and
numbers cannot be labels, because each new value is a new series that is kept.

## SCF0209 The protection of a function is not written correctly

These belong on an async function that returns a `Result`, in any order:

```rust
#[retry(attempts = 3, delay = "200ms", when = PriceError::is_temporary)]
#[circuit_breaker(failures = 5, open = "30s")]
#[concurrency(20)]
#[fallback(last_known)]
async fn price(&self, item: ItemId) -> Result<Price, PriceError>
```

`last_known` takes the same arguments, and then the error. The error of a
function with a circuit breaker or a limit is made from
`scafra::resilience::Rejected`: write `#[error("{0}")]` and `#[from]` on a
variant of it, so that it stays among the sources and `#[on_message]` sees an
open circuit. Arguments are cloned, because the function can run several times.

## SCF0210 A route is not written correctly

```rust
#[get("/orders/{id}")]
async fn show(orders: Arc<dyn Orders>, Path(id): Path<i64>) -> Result<Json<Order>>
```

The path starts with `/`, a parameter is written as `{id}`, and the function is
async. `Arc<T>`, `Settings<T>` and the other parts of Scafra are injected; all
other arguments are read from the request. `Path<(A, B)>` takes one value for
each parameter of the path, `{*rest}` too.

The return type must be an answer: `String`, `Json<T>` with `T: Serialize`,
`Result<T, E>` of answers, or another type with `IntoResponse`. Otherwise the
compiler names the missing trait at the return type, for example ``the trait
bound `Order: Serialize` is not satisfied``, and then says that the function is
not a `Handler<_, _>`; the first message is the cause.

## SCF0211 A controller is not written correctly

`#[controller("/orders")]` belongs on a struct, and `#[routes]` on its `impl`
block. Handlers are async and take `&self` first. `Path<(A, B)>` takes one
value for each parameter of the controller path and of the route path; the
build stops when it has fewer. A router that nests the controller under a path
with parameters adds them, so more values are left to the request.

## SCF0212 The access to a route is not written correctly

`#[public]` and `#[authenticated]` take no arguments. `#[roles("admin",
"clerk")]` lets in callers with one of the roles, and `#[scopes("orders:read")]`
callers with all scopes. A route cannot be public and ask for a role.

`#[authenticated]`, `#[roles]` and `#[scopes]` need the `security` Cargo
feature; `scafra add security` selects it. Without it the build stops at such
an attribute of a route with ``no `security` in the root`` and a note that the
item is gated behind the `security` feature. On a controller, the application
refuses to start when one of its routes is not `#[public]`.

## SCF0213 An option of a route is not written correctly

`#[version(1, 2)]` takes whole numbers from 1. `#[limits(body = "2GB", timeout =
"10m")]` takes sizes in `B`, `KB`, `MB` and `GB`, and times in `ms`, `s`, `m`
and `h`. `#[layer(...)]` takes a Tower layer.

## SCF0215 A rule about access cannot be used

`#[authorize(may_read(user, order))]` is written on an async function or method
that returns a `Result`, and names a function that answers `bool` or a
`Result<bool, _>`. The arguments are those of the function it protects. `user` is
the caller.

## SCF0216 A cache attribute is not written correctly

`#[cached("prices", key = id)]`, `#[cache_put("prices", key = price.id)]` and
`#[cache_evict("prices", key = id)]` belong on an async function that returns a
`Result`. The first text is the name of the cache in `cache.caches`, and `key`
is one of the arguments, or something made from them. `#[cache_evict("prices",
all)]` empties the whole cache. The crate `scafra-cache` has to be in
`Cargo.toml`: `scafra add cache`.

## SCF0217 A message is not written correctly

`#[derive(Message)]` belongs on a type that also derives `Serialize` and
`Deserialize`, with `#[message("orders.placed", key = id)]`. The text is the
topic, and `key` is the field that keeps messages in order. `#[on_message]`
belongs on an async function whose first argument is a reference to the message.
The other arguments are components. The crate `scafra-messaging` has to be in
`Cargo.toml`: `scafra add messaging`.

## SCF0218 A job is not written correctly

`#[job]` belongs on an async function whose first argument is a reference to a
type that derives `Serialize` and `Deserialize`. The other arguments are
components. `queue.add(&value)` runs it. `#[job(retries = 5, concurrency = 2,
timeout = "10m")]` says how.

## SCF0219 A tool is not written correctly

`#[tool]` belongs on an async function with a comment, which tells AI agents what
it is for. The first argument is a reference to what the agent sends: a type that
derives `Deserialize` and `Schema`, or `&Nothing`. The other arguments are
components. The function returns what a route could return, such as `Json<T>`. The
crate `scafra-mcp` has to be in `Cargo.toml`: `scafra add mcp`.

## SCF0220 Settings are not written correctly

`#[derive(Config)]` belongs on a struct with `#[config(prefix = "mail")]`, which
also derives `Serialize`, `Deserialize`, `Debug` and `Default`.

## SCF0221 A rule for input is not written correctly

`#[validate(...)]` accepts `length(min = 1, max = 100)`, `range(min = 1)`,
`email`, `pattern = "..."`, `required`, `nested` and `custom = function`.

## SCF0222 An error type is not written correctly

`#[derive(Problem)]` belongs on an enum where each variant has a status:

```rust
#[problem(status = 409, code = "order_closed")]
Closed,
```

## SCF0301 A table is not written correctly

`#[derive(Entity)]` needs `#[entity(table = "orders")]` and one field with
`#[id]`. `#[id(assigned)]` is for ids that the application makes. `#[version]`,
`#[created_at]`, `#[updated_at]`, `#[search]` and `#[belongs_to(Customer)]` are
optional.

`#[id]` means that the database chooses the key. The migrations must give the
column a way to do so: a key of integers, an identity, a default such as
`gen_random_uuid()`, or a trigger. Otherwise SQLite saves the row without a key,
and the table can no longer be read. For a `Uuid` that the application makes,
write `#[id(assigned)]`, enable the `uuid` feature of `scafra` and set the key
with `Uuid::new_v4()` (the `v4` feature of the `uuid` crate).

## SCF0302 A repository is not written correctly

`#[repository]` belongs on a trait. Methods without a body have `#[query]`:

```rust
#[repository]
pub trait Orders: Crud<Order, i64> {
    #[query("select * from orders where customer = :customer")]
    async fn of(&self, customer: &str, page: Page) -> Result<Slice<Order>, DataError>;
}
```

Every `:name` is an argument of the method, and every argument is used.

## SCF0303 SQL that Scafra cannot read

Scafra reads the query while the application is compiled, to check it against
the migrations. Check the SQL. When the database accepts it, write
`#[query(unchecked, "...")]` to skip the check.

## SCF0304 A table or a column does not exist

The files in `migrations` do not make what the query uses. Correct the name, or
add a migration with `scafra generate migration <name>`.

Tables that are made elsewhere are not known. Write `#[query(unchecked, ...)]`
or `#[entity(table = "...", unchecked)]` for them.

## SCF0305 A query does not return what its type reads

The result has no column with the name of a field. Name it in the query,
`count(*) as orders`, or write `#[column("...")]` on the field.

## SCF0306 A transaction is not written correctly

`#[transactional]` belongs on an async function that returns a `Result`. `Err`
rolls back. It accepts `read_only`, `nested`, `isolation = serializable` and
`timeout = "2s"`.

## SCF0307 The migrations cannot be used

Files in `migrations` are called `<number>_<description>.sql`, for example
`0001_create_orders.sql`, and each number is used once. `scafra generate
migration <name>` finds the next number.

## SCF0308 No tenant is known

The table belongs to tenants, and nothing says which one the work is for. A
request has the tenant that `data.tenants.from` finds. A job, a consumer or a
test names it: `Tenant::new("north")?.scope(work).await`.

A query of your own on such a type compares the column with `:tenant`, as in
`select * from orders where tenant = :tenant`. Scafra fills in the value.

## SCF0501 The configuration is not valid

The program lists every setting that is unknown, missing or has the wrong type,
and the file or variable it comes from. The values are not shown, because they
can be secret.

`scafra explain config` shows all settings, and `scafra config schema` writes a
schema that lets an editor check the files.

## SCF0502 The address of the server is not valid

`server.host` must be an IP address, for example `127.0.0.1`, or `0.0.0.0` to
accept connections from other machines.

## SCF0600 A database operation failed

The log has the answer of the database.

## SCF0601 The port is in use

Another program listens on `server.port`, often an earlier start of the same
application. Stop it, or choose another port: `cargo run -- --server.port=8081`.

## SCF0602 The address of the database is missing or not valid

Set `data.url`, or the variable `SCAFRA_DATA_URL`:

- `postgres://user:password@localhost/shop`
- `mysql://user:password@localhost/shop`
- `sqlite://shop.db`

In debug builds Scafra starts a database in a container when the address is
missing, unless `data.dev_service` is `false`.

## SCF0603 The database does not answer

The address is valid, but no connection could be made in
`data.acquire_timeout_seconds`. Check that the server runs, that it can be
reached from this machine, and the user and password.

## SCF0604 The schema is older than the application

Release builds do not change the database at startup, so that you decide when it
happens. Run `<application> migrate` before you start the new version, or set
`data.migrate: true`.

When a migration was edited after it ran, put the old text back and add a new
migration.

## SCF0605 A migration failed

The error has the answer of the database. A migration that failed was rolled
back, except on MySQL, which saves each statement on its own.

## SCF0606 A function at startup or shutdown failed

A function with `#[on_start]`, `#[on_ready]`, `#[on_shutdown]` or `#[seed]`, or
the `main` of a program without a server, returned an error. The log has it.

## SCF0607 The shutdown took too long

Something did not stop in `shutdown.grace_period_seconds`, so the process ended.
Long work should listen to `Tasks::stopping`.

## SCF0608 A component could not be made

A provider returned an error at startup. The log names the provider. The error
itself is not shown, because it can hold secrets; log it in the provider.

## SCF0609 The server could not start

The settings of the server or the security are not valid together. A protected
route needs `security.enabled: true` and the `security` feature.

## SCF0610 A part of the application did not start or stop

The log names the part.

## SCF0611 The scheduler could not start

A task in `scheduler.tasks` is unknown, or its interval is not valid.

## SCF0612 The certificate of the server cannot be used

`server.tls.certificate` and `server.tls.key` are files in the PEM format, and
belong together. The certificate comes first in its file, then those of the
issuers. The user that runs the application must be able to read both.
`server.tls.client_ca` is such a file too, with at least one certificate.

## SCF0620 No program can start containers

A database or another service is not configured, so Scafra wanted to start one in
a container. It uses Docker or Podman, whichever answers first.

- Install and start Docker or Podman, or
- set the address of the service, for example `SCAFRA_DATA_URL`.

`SCAFRA_CONTAINER_RUNTIME` chooses another program with the same commands.

## SCF0621 A container could not be started

The message has the answer of Docker or Podman. Often the image could not be
downloaded. `SCAFRA_DEV_POSTGRES_IMAGE` chooses another image, and `scafra
services --stop` removes the containers, so the next start is a fresh one.
