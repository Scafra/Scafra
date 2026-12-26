//! Procedural macros for Scafra.
//!
//! The macros in this crate intentionally generate small, inspectable impls.
//! They do not perform runtime type discovery.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

use proc_macro::TokenStream;

mod bean;
mod cache;
mod checked;
mod client;
mod config;
mod controller;
mod diagnostics;
mod entity;
mod functions;
mod logger;
mod main_macro;
mod message;
mod parse;
mod problem;
mod repository;
mod resilience;
mod route;
mod routes;
#[cfg(feature = "sql")]
mod schema;
mod scope;
mod service;
mod sql;
#[path = "test.rs"]
mod test_macro;
mod tool;
mod validate;
#[cfg(feature = "sql")]
mod walk;

/// Runs an expansion that works on `proc_macro2` tokens.
macro_rules! attribute {
    ($code:literal, $(#[$attribute:meta])* $name:ident => |$attr:ident, $item:ident| $expand:expr) => {
        $(#[$attribute])*
        #[proc_macro_attribute]
        pub fn $name(attr: TokenStream, item: TokenStream) -> TokenStream {
            let ($attr, $item) = (attr.into(), item.into());
            diagnostics::into_token_stream($code, $expand)
        }
    };
}

macro_rules! derive {
    ($code:literal, $(#[$attribute:meta])* $function:ident, $name:ident $(($($helper:ident),*))? => $expand:path) => {
        $(#[$attribute])*
        #[proc_macro_derive($name $(, attributes($($helper),*))?)]
        pub fn $function(input: TokenStream) -> TokenStream {
            diagnostics::into_token_stream($code, syn::parse(input).and_then($expand))
        }
    };
}

/// Makes a struct a component: it is created once from its fields, and given to
/// those that ask for it.
///
/// ```ignore
/// #[service]
/// pub struct OrderService {
///     orders: Arc<dyn Orders>,          // the component that implements the trait
///     settings: Settings<ShopSettings>, // a section of the configuration
///     #[state]
///     running: AtomicU32,               // made with `Default` and not injected
/// }
/// ```
///
/// | Option | Meaning |
/// |---|---|
/// | `default` | gives way to another component of the same type |
/// | `keep` | created although nothing asks for it |
/// | `order = 10` | the place in a `Vec<Arc<dyn Trait>>` |
/// | `scope = request` | one for each request, taken as `Scoped<T>` |
/// | `scope = transient` | one for each component that asks |
/// | `when = "mail.kind = smtp"` | only with this configuration |
///
/// A field is `Arc<T>`, `Arc<dyn Trait>`, a `Clone` type of the framework,
/// `Option<...>`, `Vec<...>`, `Lazy<...>` or `Settings<...>`. A dependency that is
/// missing, or that two components fit, stops the build.
#[proc_macro_attribute]
pub fn service(attr: TokenStream, item: TokenStream) -> TokenStream {
    diagnostics::into_token_stream("SCF0201", service::expand_service(attr, item))
}

/// The same as `#[service]`, for something that you would not call a service.
#[proc_macro_attribute]
pub fn component(attr: TokenStream, item: TokenStream) -> TokenStream {
    diagnostics::into_token_stream("SCF0201", service::expand_service(attr, item))
}

/// On a trait: writes an implementation for the database of the application.
///
/// ```ignore
/// #[repository]
/// pub trait Orders: Crud<Order, i64> {
///     #[query("select * from orders where status = :status order by id")]
///     async fn by_status(&self, status: Status, page: Page) -> Result<Slice<Order>, DataError>;
///
///     #[query("update orders set status = 'closed' where id = :id")]
///     async fn close(&self, id: i64) -> Result<u64, DataError>;
/// }
/// ```
///
/// `Crud` gives `insert`, `find`, `get`, `update`, `delete`, `list` and `count`.
/// What a query returns decides how it runs:
///
/// | Returns | Meaning |
/// |---|---|
/// | `Vec<T>` | every row |
/// | `Option<T>` | the first row, or `None` |
/// | a single value, such as `i64` | the first column of one row, for example of `count(*)` |
/// | `Slice<T>` | a page. The function also takes a `Page` |
/// | `u64` | how many rows were changed |
/// | `()` | nothing |
///
/// `T` is an entity or a type with `#[derive(Row)]`. `:name` an argument, and it is always sent beside the SQL. The build compares the
/// query with the files in `migrations`. `#[query(unchecked, "...")]` skips that.
///
/// Options are `postgres`, `mysql`, `sqlite` and `migrations = "reporting"`, for a
/// second database, and those of `#[service]`.
///
/// On a struct it is the same as `#[service]`.
#[proc_macro_attribute]
pub fn repository(attr: TokenStream, item: TokenStream) -> TokenStream {
    match syn::parse::<syn::ItemTrait>(item.clone()) {
        Ok(item) => diagnostics::into_token_stream(
            "SCF0302",
            repository::expand_repository_trait(attr.into(), item),
        ),
        Err(_) => diagnostics::into_token_stream("SCF0201", service::expand_service(attr, item)),
    }
}

/// The name of `#[provides]` in version 0.1.
#[proc_macro_attribute]
pub fn bean(attr: TokenStream, item: TokenStream) -> TokenStream {
    diagnostics::into_token_stream("SCF0202", bean::expand_bean(attr, item))
}

/// Makes what a function returns a component. Use it for types of other crates.
///
/// ```ignore
/// #[provides]
/// pub async fn search(settings: Settings<SearchSettings>) -> Result<SearchClient, SearchError> {
///     SearchClient::connect(&settings.url).await
/// }
/// ```
///
/// The arguments are components. The function can be async, and return a `Result`;
/// an error stops the start. The options are those of `#[service]`, such as
/// `default`, `keep` and `when = "..."`. The function must be `pub`.
#[proc_macro_attribute]
pub fn provides(attr: TokenStream, item: TokenStream) -> TokenStream {
    diagnostics::into_token_stream("SCF0202", bean::expand_bean(attr, item))
}

/// Tells two components of the same type apart. The name is a type, so a typing
/// mistake stops the build.
///
/// ```ignore
/// pub struct Reporting;
///
/// #[provides]
/// #[qualifier(Reporting)]
/// pub async fn reporting(databases: Databases) -> Result<Db, DataError> {
///     databases.open("reporting").await
/// }
///
/// #[service]
/// pub struct Reports {
///     #[qualifier(Reporting)]
///     db: Db,
/// }
/// ```
#[proc_macro_attribute]
pub fn qualifier(attr: TokenStream, item: TokenStream) -> TokenStream {
    diagnostics::into_token_stream(
        "SCF0203",
        functions::expand_qualifier(attr.into(), item.into()),
    )
}

/// A struct that sees every component when it is made: `#[post_processor]`.
#[proc_macro_attribute]
pub fn post_processor(attr: TokenStream, item: TokenStream) -> TokenStream {
    diagnostics::into_token_stream("SCF0201", bean::expand_post_processor(attr, item))
}

/// Reads a struct from a section of the configuration. Inject it as
/// `Settings<T>`.
///
/// ```ignore
/// #[derive(Debug, Serialize, Deserialize, Config)]
/// #[config(prefix = "library")]
/// #[serde(default)]
/// pub struct LibrarySettings {
///     /// How long a reader keeps a book.
///     #[validate(range(min = 1, max = 365))]
///     pub loan_days: u64,
/// }
/// ```
///
/// `library.loan_days` comes from `application.yaml`, a file for the profile such as
/// `application-dev.yaml`, or the environment as `SCAFRA_LIBRARY_LOAN_DAYS`. All
/// mistakes are reported together before the application starts, also keys that
/// nothing reads. `scafra config schema` writes the comments for the editor.
#[proc_macro_derive(Config, attributes(config, validate))]
pub fn config(input: TokenStream) -> TokenStream {
    diagnostics::into_token_stream("SCF0220", config::expand_config(input))
}

/// A struct whose methods answer requests. Its fields are components.
///
/// ```ignore
/// #[controller("/orders", authenticated)]
/// pub struct OrderController {
///     service: Arc<OrderService>,
/// }
///
/// #[routes]
/// impl OrderController {
///     /// Places an order.
///     #[post("/")]
///     async fn place(&self, Valid(order): Valid<Json<PlaceOrder>>) -> Result<Created<Order>, OrderError> {
///         Ok(Created::new(self.service.place(order).await?))
///     }
/// }
/// ```
///
/// | Option | Meaning |
/// |---|---|
/// | `public` | anyone may use the routes |
/// | `authenticated` | the caller must be signed in |
/// | `version = 2` | the version of the API that the routes belong to |
///
/// `#[roles]`, `#[scopes]`, `#[layer]` and `#[limits]` on the struct are for every
/// route in it.
#[proc_macro_attribute]
pub fn controller(attr: TokenStream, item: TokenStream) -> TokenStream {
    diagnostics::into_token_stream("SCF0211", controller::expand_controller(attr, item))
}

/// On the `impl` of a controller: its methods with `#[get]` and the like are
/// routes.
#[proc_macro_attribute]
pub fn routes(_attr: TokenStream, item: TokenStream) -> TokenStream {
    diagnostics::into_token_stream("SCF0211", routes::expand_routes(_attr, item))
}

/// Starts the application. Every component, route and job is found while building.
///
/// ```ignore
/// #[scafra::main]
/// async fn main() {}
/// ```
///
/// The body runs first, before the configuration is read.
///
/// | Option | Meaning |
/// |---|---|
/// | `modules(greeting_kit)` | uses the components of these libraries |
/// | `layer = function` | a Tower layer around the whole application |
/// | `worker` | a program without a web server. `main` can take components |
/// | `cli` | the same for a command, which ends when `main` does |
/// | `config_loader = function` | makes the `ConfigLoader`, once and after the body |
#[proc_macro_attribute]
pub fn main(attr: TokenStream, item: TokenStream) -> TokenStream {
    diagnostics::into_token_stream("SCF0204", main_macro::expand_main(attr.into(), item.into()))
}

/// Adds structured logging spans to functions and impl methods.
#[proc_macro_attribute]
pub fn logger(_attr: TokenStream, item: TokenStream) -> TokenStream {
    diagnostics::into_token_stream("SCF0206", logger::expand_logger(item.into()))
}

attribute! {
    "SCF0210",
    /// Answers `GET`: on an async function, or on a method below `#[routes]`.
    ///
    /// ```ignore
    /// /// Finds an order.
    /// #[get("/orders/{id}")]
    /// #[authenticated]
    /// async fn find(orders: Arc<dyn Orders>, Path(id): Path<i64>) -> Result<Json<Order>> {
    ///     Ok(Json(orders.get(&id).await?))
    /// }
    /// ```
    ///
    /// An argument is a component or a part of the request: `Path`, `Query`, `Json`,
    /// `Form`, `Valid<...>`, `CurrentUser`, `Session` or anything else that Axum can
    /// extract. A body comes last.
    ///
    /// A function returns anything that Axum can answer with, such as `Json<T>`,
    /// `Created<T>`, `NoContent`, a `View` or a `Result`. The comment, the types and
    /// the errors are in the OpenAPI document. Two routes with the same method and path
    /// stop the build.
    get => |attr, item| functions::expand_route("get", attr, item)
}
attribute! {
    "SCF0210",
    /// Answers `POST`. The body is an argument such as `Valid<Json<PlaceOrder>>`.
    ///
    /// It is written like [`macro@get`].
    post => |attr, item| functions::expand_route("post", attr, item)
}
attribute! {
    "SCF0210",
    /// Answers `PUT`, which replaces something.
    ///
    /// It is written like [`macro@get`].
    put => |attr, item| functions::expand_route("put", attr, item)
}
attribute! {
    "SCF0210",
    /// Answers `PATCH`, which changes a part of something.
    ///
    /// It is written like [`macro@get`].
    patch => |attr, item| functions::expand_route("patch", attr, item)
}
attribute! {
    "SCF0210",
    /// Answers `DELETE`.
    ///
    /// It is written like [`macro@get`].
    delete => |attr, item| functions::expand_route("delete", attr, item)
}
attribute! {
    "SCF0210",
    /// Answers `HEAD`. A route with `#[get]` answers it already, without the body.
    ///
    /// It is written like [`macro@get`].
    head => |attr, item| functions::expand_route("head", attr, item)
}
attribute! {
    "SCF0210",
    /// Answers `OPTIONS`. `server.cors` answers browsers already.
    ///
    /// It is written like [`macro@get`].
    options => |attr, item| functions::expand_route("options", attr, item)
}

attribute! {
    "SCF0212",
    /// Anyone may call the route, also when `security.enabled` is true.
    public => |attr, item| functions::expand_route_option("public", attr, item)
}
attribute! {
    "SCF0212",
    /// The caller must be signed in. Otherwise the answer is 401.
    ///
    /// With `security.enabled: true` this is what every route asks for.
    authenticated => |attr, item| functions::expand_route_option("authenticated", attr, item)
}
attribute! {
    "SCF0212",
    /// The caller has one of the roles: `#[roles("clerk", "manager")]`.
    ///
    /// Otherwise the answer is 403. It is checked before the body is read. A role on the
    /// controller and one on the route are both needed.
    roles => |attr, item| functions::expand_route_option("roles", attr, item)
}
attribute! {
    "SCF0212",
    /// The token has every scope: `#[scopes("orders:read", "orders:write")]`.
    ///
    /// Otherwise the answer is 403.
    scopes => |attr, item| functions::expand_route_option("scopes", attr, item)
}
attribute! {
    "SCF0215",
    /// Checks a rule before a function runs, wherever it is called from.
    ///
    /// ```ignore
    /// fn can_edit(user: &CurrentUser, order: &Order) -> bool {
    ///     user.has_role("clerk") || user.name() == Some(&order.customer)
    /// }
    ///
    /// #[authorize(can_edit(order))]
    /// async fn change(&self, order: Order) -> Result<Order> { ... }
    /// ```
    ///
    /// The rule gets the caller first, and then references to what is named.
    /// Write `can_edit(order).await` when it is async. Without a caller the
    /// function answers `AccessDenied`, so its error must be made from that.
    authorize => |attr, item| functions::expand_authorize(attr, item)
}
attribute! {
    "SCF0213",
    /// The versions of the API that a route belongs to: `#[version(2)]` or
    /// `#[version(1, 2)]`.
    ///
    /// `server.versioning.by` says where a client writes the version, and
    /// `server.versioning.deprecated` tells clients that an old one ends.
    version => |attr, item| functions::expand_route_option("version", attr, item)
}
attribute! {
    "SCF0213",
    /// Gives a route its own limits.
    ///
    /// ```ignore
    /// #[post("/sign-in")]
    /// #[public]
    /// #[limits(rate = "5/1m", body = "10KB", timeout = "5s")]
    /// async fn sign_in() { ... }
    /// ```
    ///
    /// | Option | Meaning |
    /// |---|---|
    /// | `body = "2GB"` | the largest body; the answer is 413 |
    /// | `timeout = "10m"` | how long the answer may take; the answer is 408 |
    /// | `rate = "100/1h"` | how many calls; the answer is 429 with `Retry-After` |
    /// | `by = user` | counts for each user and not for each address. A function of your own can also decide |
    limits => |attr, item| functions::expand_route_option("limits", attr, item)
}
attribute! {
    "SCF0213",
    /// Answers with 304 and no body when the client has the content already.
    /// The answer can have an `ETag`; otherwise one is made from the content.
    etag => |attr, item| functions::expand_route_option("etag", attr, item)
}
attribute! {
    "SCF0213",
    /// Runs a route once for each `Idempotency-Key` that a client sends, and
    /// answers a repeated call with the first answer:
    /// `#[idempotent(keep = "24h", required)]`.
    idempotent => |attr, item| functions::expand_route_option("idempotent", attr, item)
}
attribute! {
    "SCF0213",
    /// Adds a Tower layer to a route, or to every route of a controller:
    /// `#[layer(CompressionLayer::new())]`.
    layer => |attr, item| functions::expand_route_option("layer", attr, item)
}
attribute! {
    "SCF0210",
    /// Adds an ordinary Axum router to the application.
    ///
    /// ```ignore
    /// #[router]
    /// fn old_routes() -> axum::Router {
    ///     axum::Router::new().route("/old", axum::routing::get(old))
    /// }
    /// ```
    ///
    /// The arguments are components. The security of the application applies to these
    /// routes too.
    router => |attr, item| functions::expand_router(attr, item)
}
attribute! {
    "SCF0205",
    /// Runs before the server opens its port. An error stops the start.
    ///
    /// ```ignore
    /// #[on_start]
    /// async fn warm(cache: Arc<Prices>) -> Result<(), PriceError> {
    ///     cache.fill().await
    /// }
    /// ```
    ///
    /// The arguments are components. Options are `order = 1`, where lower runs first,
    /// and `when = "..."`.
    on_start => |attr, item| functions::expand_hook("on_start", attr, item)
}
attribute! {
    "SCF0205",
    /// Runs when the server answers requests. It is written like `#[on_start]`.
    on_ready => |attr, item| functions::expand_hook("on_ready", attr, item)
}
attribute! {
    "SCF0205",
    /// Runs when the last request has been answered, before connections are closed.
    ///
    /// It is written like `#[on_start]`, and shares the time in
    /// `shutdown.grace_period_seconds` with everything else that stops.
    on_shutdown => |attr, item| functions::expand_hook("on_shutdown", attr, item)
}
attribute! {
    "SCF0205",
    /// Runs when an event of the type of its first argument is published.
    ///
    /// ```ignore
    /// #[on_event(after_commit, background)]
    /// async fn confirm(event: &OrderPlaced, mailer: Mailer) -> Result<(), MailError> { ... }
    ///
    /// self.events.publish(OrderPlaced { id }).await?;
    /// ```
    ///
    /// | Option | Meaning |
    /// |---|---|
    /// | none | runs at once and in the same transaction. An error goes to the publisher |
    /// | `after_commit` | waits until the transaction is saved, and does not run when it is not |
    /// | `background` | the publisher does not wait. Errors are in the log and the metrics |
    /// | `order = 10` | lower runs first |
    /// | `when = "..."` | only with this configuration |
    ///
    /// An event stays in this process. `#[on_message]` is for other services.
    on_event => |attr, item| functions::expand_listener(attr, item)
}
attribute! {
    "SCF0207",
    /// Runs by the clock.
    ///
    /// ```ignore
    /// #[scheduled(cron = "0 3 * * *", timezone = "Europe/Copenhagen", lock)]
    /// async fn close_the_day(orders: Arc<dyn Orders>) -> Result<(), DataError> { ... }
    /// ```
    ///
    /// | Option | Meaning |
    /// |---|---|
    /// | `cron = "0 3 * * *"` | at these times. The build checks the expression |
    /// | `every = "30s"` | this often, from start to start |
    /// | `delay = "30s"` | this long after it ended |
    /// | `timezone = "..."` | for `cron`. Without it, `jobs.timezone` |
    /// | `lock` | one instance only runs it |
    /// | `overlap = skip`, `queue`, `parallel` | when it still runs at the next time |
    /// | `missed = once`, `skip`, `all` | when its time passed while nothing ran |
    /// | `name = "..."` | the name in the configuration. Otherwise that of the function |
    /// | `when = "..."` | only with this configuration |
    ///
    /// `jobs.tasks.<name>` in the configuration changes the time or turns it off.
    scheduled => |attr, item| functions::expand_scheduled(attr, item)
}
attribute! {
    "SCF0218",
    /// Does work that must survive a restart. The table of jobs is in the database, so a
    /// job is saved together with the rest of a transaction.
    ///
    /// ```ignore
    /// #[derive(Serialize, Deserialize)]
    /// pub struct MakeReport { pub customer: i64 }
    ///
    /// #[job(retries = 5, timeout = "10m")]
    /// async fn make_report(work: &MakeReport, reports: Arc<Reports>) -> Result<(), ReportError> { ... }
    ///
    /// queue.add(&MakeReport { customer }).await?;
    /// ```
    ///
    /// | Option | Meaning |
    /// |---|---|
    /// | `retries = 5` | how often it is tried again |
    /// | `concurrency = 2` | how many run at the same time in this process |
    /// | `timeout = "10m"` | how long one may take |
    /// | `name = "..."` | the name in the table. Otherwise that of the function |
    /// | `when = "..."` | only with this configuration |
    ///
    /// Another instance takes over when one disappears, so a job can run twice.
    job => |attr, item| functions::expand_job(attr, item)
}
attribute! {
    "SCF0217",
    /// Takes messages from Kafka, NATS or RabbitMQ. `scafra-messaging` describes it.
    ///
    /// ```ignore
    /// #[on_message(group = "mail", retries = 5, once)]
    /// async fn confirm(order: &OrderPlaced, mailer: Mailer) -> Result<(), MailError> { ... }
    /// ```
    ///
    /// | Option | Meaning |
    /// |---|---|
    /// | `group = "mail"` | those with the same group share the messages. Otherwise the name of the application |
    /// | `concurrency = 4` | how many are handled at the same time |
    /// | `retries = 5` | how often it is tried again before it goes to the dead topic |
    /// | `once` | a message that comes twice is handled once. Needs the database |
    /// | `name = "..."` | the name in the metrics and the configuration |
    /// | `when = "..."` | only with this configuration |
    on_message => |attr, item| message::expand_on_message(attr, item)
}
attribute! {
    "SCF0219",
    /// Lets AI agents call a function, with the Model Context Protocol.
    ///
    /// ```ignore
    /// /// Finds an order by its number.
    /// #[tool(read_only, scopes("orders:read"))]
    /// async fn find_order(input: &OrderNumber, orders: Arc<dyn Orders>) -> Result<Json<Order>> { ... }
    /// ```
    ///
    /// The first argument is what the agent sends, and the others are
    /// components. The comment is required, because agents choose by it.
    /// `scafra-mcp` describes the options and who may call.
    tool => |attr, item| tool::expand(attr, item)
}
attribute! {
    "SCF0208",
    /// Measures how long a function takes, and whether it succeeds:
    /// `#[timed]`, or `#[timed("shop.import.duration")]` for a name of its own.
    timed => |attr, item| functions::expand_measured("timed", attr, item)
}
attribute! {
    "SCF0208",
    /// Counts the calls of a function, and whether they succeed: `#[counted]`,
    /// or `#[counted("shop.imports")]` for a name of its own.
    counted => |attr, item| functions::expand_measured("counted", attr, item)
}
attribute! {
    "SCF0211",
    /// Writes a client for another HTTP service from a trait. Add the crate
    /// `scafra-client`, which describes it.
    http_client => |attr, item| syn::parse2(item).and_then(|item| client::expand(attr, item))
}
attribute! {
    "SCF0216",
    /// Remembers what an async function answers: `#[cached("prices", key = item)]`.
    /// `scafra-cache` describes it.
    cached => |attr, item| cache::expand(cache::Kind::Cached, attr, item)
}
attribute! {
    "SCF0216",
    /// Runs the function every time, and remembers its answer:
    /// `#[cache_put("prices", key = price.item)]`.
    cache_put => |attr, item| cache::expand(cache::Kind::Put, attr, item)
}
attribute! {
    "SCF0216",
    /// Removes a value when the function has succeeded:
    /// `#[cache_evict("prices", key = item)]`, or `#[cache_evict("prices", all)]`.
    cache_evict => |attr, item| cache::expand(cache::Kind::Evict, attr, item)
}
attribute! {
    "SCF0209",
    /// Runs an async function again when it fails:
    /// `#[retry(attempts = 3, delay = "200ms", when = MyError::is_temporary)]`.
    ///
    /// The wait doubles each time and is partly random. The arguments are
    /// cloned for each attempt, so do not use it for work that must happen only
    /// once.
    retry => |attr, item| resilience::expand("retry", attr, item)
}
attribute! {
    "SCF0209",
    /// Stops calling what fails: `#[circuit_breaker(failures = 5, open = "30s")]`.
    /// The error of the function is made from `scafra::resilience::Rejected`.
    circuit_breaker => |attr, item| resilience::expand("circuit_breaker", attr, item)
}
attribute! {
    "SCF0209",
    /// So many calls run at the same time, and the others are refused:
    /// `#[concurrency(20)]`.
    concurrency => |attr, item| resilience::expand("concurrency", attr, item)
}
attribute! {
    "SCF0209",
    /// Asks another function when this one cannot answer now:
    /// `#[fallback(last_known)]`. It takes the same arguments, and the error.
    fallback => |attr, item| resilience::expand("fallback", attr, item)
}
attribute! {
    "SCF0205",
    /// Fills the database with data for development. Runs with
    /// `scafra db seed` and never by itself.
    seed => |attr, item| functions::expand_hook("seed", attr, item)
}
attribute! {
    "SCF0306",
    /// Runs a function in a transaction. `Ok` saves. `Err`, a panic and a client that
    /// goes away undo everything.
    ///
    /// ```ignore
    /// #[transactional]
    /// pub async fn place(&self, order: Order) -> Result<Order, OrderError> {
    ///     let order = self.orders.insert(order).await?;
    ///     self.events.publish(OrderPlaced { id: order.id }).await?;
    ///     Ok(order)
    /// }
    /// ```
    ///
    /// | Option | Meaning |
    /// |---|---|
    /// | `read_only` | cannot change anything, and can use a replica |
    /// | `isolation = serializable` | also `read_committed` and `repeatable_read` |
    /// | `timeout = "5s"` | how long it may take |
    /// | `nested` | a savepoint in the transaction that runs already |
    ///
    /// A function that is called in a transaction becomes part of it. The error is made
    /// from `DataError`, so it needs `From<DataError>`.
    transactional => |attr, item| functions::expand_transactional(attr, item)
}
attribute! {
    "SCF0204",
    /// Starts the application for one test.
    ///
    /// ```ignore
    /// #[scafra::test(replace(fake_orders))]
    /// async fn an_order_is_found(app: TestApp) {
    ///     app.get("/orders/1").await.assert_status(200);
    /// }
    /// ```
    ///
    /// A test can also take components, in the same way as another component does:
    /// `async fn prices_are_added(orders: Arc<OrderService>)`.
    ///
    /// | Option | Meaning |
    /// |---|---|
    /// | `replace(fake_orders)` | uses what this function returns, and does not create the component of the same type |
    /// | `config("shop.open" = "false")` | sets a value |
    /// | `server` | opens a port, for sockets and other programs |
    ///
    /// The profile is `test`. Each test has a database of its own, mail is kept and
    /// not sent, and the clock stands still until `app.advance(...)`.
    test => |attr, item| test_macro::expand_test(attr, item)
}

derive! {
    "SCF0301",
    /// A row of a table.
    ///
    /// ```ignore
    /// #[derive(Debug, Clone, Serialize, Entity)]
    /// #[entity(table = "orders")]
    /// pub struct Order {
    ///     #[id]
    ///     pub id: i64,
    ///     #[search]
    ///     pub status: Status,
    ///     #[belongs_to(Customer)]
    ///     pub customer: i64,
    ///     #[column(json)]
    ///     pub address: Address,
    ///     #[version]
    ///     pub version: i64,
    /// }
    /// ```
    ///
    /// | On a field | Meaning |
    /// |---|---|
    /// | `#[id]` | the key, which the database chooses. `#[id(assigned)]` when you do |
    /// | `#[column(name = "...")]` | the column has another name |
    /// | `#[column(json)]` | saved as JSON |
    /// | `#[column(text = "...")]` | a type of PostgreSQL, such as `citext`, that is read as text |
    /// | `#[version]` | counts changes. Saving an old version is `DataError::Stale` |
    /// | `#[created_at]`, `#[updated_at]` | set by the framework |
    /// | `#[search]` | can be used in a `Search` |
    /// | `#[belongs_to(T)]` | the key of another table, for `ChildrenOf` |
    /// | `#[tenant]` | who the row belongs to. Nobody else can read it |
    ///
    /// On the struct, `migrations = "reporting"` compares it with other files, and
    /// `unchecked` with none.
    entity, Entity(entity, id, column, version, created_at, updated_at, search, belongs_to, tenant) => entity::expand_entity
}
derive! {
    "SCF0217",
    /// A type that is sent to other services: `#[message("orders.placed", key = id)]`.
    ///
    /// Messages with the same key keep their order. `scafra-messaging` describes it.
    message_type, Message(message) => message::expand_message
}
derive! {
    "SCF0301",
    /// The result of a query that is not a whole row of a table.
    ///
    /// ```ignore
    /// #[derive(Serialize, Row)]
    /// pub struct Sales { pub customer: String, pub total: i64 }
    ///
    /// #[query("select customer, sum(total) as total from orders group by customer")]
    /// async fn sales(&self) -> Result<Vec<Sales>, DataError>;
    /// ```
    row, Row(column, tenant) => entity::expand_row
}
derive! {
    "SCF0301",
    /// A separate type for an id, so an order cannot be looked up with the id of a
    /// customer: `struct OrderId(i64);`.
    id, Id => entity::expand_id
}
derive! {
    "SCF0301",
    /// An enum that is saved as text. The names follow `#[serde(rename_all)]`.
    ///
    /// ```ignore
    /// #[derive(Debug, Clone, Copy, Serialize, Deserialize, DbEnum)]
    /// #[serde(rename_all = "snake_case")]
    /// pub enum Status { Open, Sent }
    /// ```
    db_enum, DbEnum(serde) => entity::expand_db_enum
}
derive! {
    "SCF0221",
    /// Rules for input. `Valid<Json<T>>`, `Valid<Form<T>>` and the others check them, and
    /// the answer lists every invalid field.
    ///
    /// ```ignore
    /// #[derive(Deserialize, Validate, Schema)]
    /// pub struct PlaceOrder {
    ///     #[validate(email)]
    ///     pub customer: String,
    ///     #[validate(length(min = 1, max = 100), nested)]
    ///     pub lines: Vec<Line>,
    /// }
    /// ```
    ///
    /// | Rule | Meaning |
    /// |---|---|
    /// | `length(min = 1, max = 100)` | characters of a text, or items of a list |
    /// | `range(min = 1, max = 10)` | a number |
    /// | `email` | looks like a mail address |
    /// | `pattern = "^[a-z]+$"` | a regular expression, which the build checks |
    /// | `required` | an `Option` has a value |
    /// | `nested` | the rules of the type inside |
    /// | `custom = function` | a function that takes `&T` and returns `Result<(), String>` |
    ///
    /// The rules are in the OpenAPI document too.
    validate, Validate(validate) => validate::expand_validate
}
derive! {
    "SCF0221",
    /// Describes a type in the OpenAPI document, with its comments, its rules from
    /// `Validate` and its names from `serde`.
    schema, Schema(validate, serde, schemars) => validate::expand_schema
}
derive! {
    "SCF0222",
    /// Gives each variant of an error a response as `application/problem+json`.
    ///
    /// ```ignore
    /// #[derive(Debug, Problem)]
    /// pub enum OrderError {
    ///     #[problem(status = 409, code = "order_closed", detail = "The order is closed.")]
    ///     Closed,
    ///     #[problem(from)]
    ///     Data(DataError),
    /// }
    /// ```
    ///
    /// | Option | Meaning |
    /// |---|---|
    /// | `status = 409` | from 400 to 599 |
    /// | `code = "..."` | a stable name for programs. Otherwise the name of the variant |
    /// | `detail = "..."` | a text for people |
    /// | `transparent` | the error inside knows its own response |
    /// | `from` | the same, and `?` makes this variant from it |
    ///
    /// The responses are in the OpenAPI document. An error from 500 is in the log, and the
    /// client only sees a trace id.
    problem, Problem(problem) => problem::expand_problem
}

/// The SQL files of a directory, for a second database.
///
/// ```ignore
/// static REPORTING: Migrations = scafra::migrations!("migrations/reporting");
/// ```
#[proc_macro]
pub fn migrations(input: TokenStream) -> TokenStream {
    diagnostics::into_token_stream("SCF0307", main_macro::expand_migrations(input.into()))
}

/// Exports the components of a library. Write `scafra::module!();` in
/// `lib.rs` and add the library to `#[scafra::main(modules(library))]`.
#[proc_macro]
pub fn module(input: TokenStream) -> TokenStream {
    diagnostics::into_token_stream("SCF0112", main_macro::expand_module(input.into()))
}

#[doc(hidden)]
#[proc_macro]
pub fn __scafra_compose(input: TokenStream) -> TokenStream {
    diagnostics::into_token_stream("SCF0100", main_macro::expand_compose(input.into()))
}

derive! {
    "SCF0208",
    /// Labels for `Meter`. An enum is one label, and a struct has several.
    labels, Labels => functions::expand_labels
}
derive! {
    "SCF0100",
    #[doc(hidden)]
    __scafra_conditions, __ScafraConditions(__scafra) => main_macro::expand_conditions
}

#[cfg(test)]
mod tests {
    use quote::quote;

    use super::main_macro::expand_main;

    #[test]
    fn the_loader_runs_once_after_the_body_of_main() {
        let expanded = expand_main(
            quote!(config_loader = crate::configured_loader,),
            quote!(
                async fn main() {
                    user_initialization();
                }
            ),
        )
        .expect("a function path should expand")
        .to_string();
        assert_eq!(expanded.matches("crate :: configured_loader ()").count(), 1);
        assert!(
            expanded.find("user_initialization ()").unwrap()
                < expanded.find("crate :: configured_loader ()").unwrap()
        );
        assert!(expanded.contains("__scafra_graph :: boot"));
    }

    #[test]
    fn main_options_reject_unknown_duplicate_and_non_path_values() {
        for (options, diagnostic) in [
            (quote!(loader = configure), "unknown scafra::main option"),
            (
                quote!(config_loader = a, config_loader = b),
                "duplicate config_loader option",
            ),
            (
                quote!(config_loader = configure()),
                "config_loader requires a function path",
            ),
            (
                quote!(config_loader = "configure"),
                "config_loader requires a function path",
            ),
            (
                quote!(layer = || configure()),
                "layer requires a function path",
            ),
            (quote!(config_loader), "expected `=`"),
        ] {
            let error = expand_main(
                options,
                quote!(
                    async fn main() {}
                ),
            )
            .expect_err("invalid options must be rejected");
            assert!(error.to_string().contains(diagnostic), "{error}");
        }
    }

    #[test]
    fn arguments_of_main_need_a_worker() {
        let main = quote!(
            async fn main(jobs: Arc<Jobs>) {}
        );
        let error = expand_main(quote!(), main.clone()).unwrap_err();
        assert!(error.to_string().contains("worker"), "{error}");
        assert!(expand_main(quote!(worker), main)
            .unwrap()
            .to_string()
            .contains("launch_worker"));
    }
}
