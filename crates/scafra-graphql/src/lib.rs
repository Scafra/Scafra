//! GraphQL, with [`async-graphql`](https://docs.rs/async-graphql).
//!
//! A component is the root of the schema, so its fields are there in every
//! resolver:
//!
//! ```ignore
//! use async_graphql::{EmptySubscription, Object, Schema, SimpleObject, ID};
//! use scafra::prelude::*;
//! use scafra_graphql::{Answer, GraphQl};
//!
//! #[service]
//! pub struct Queries {
//!     books: Arc<dyn Books>,
//! }
//!
//! #[Object]
//! impl Queries {
//!     /// Finds a book.
//!     async fn book(&self, id: i64) -> Answer<Book> {
//!         Ok(self.books.get(&id).await?)
//!     }
//! }
//!
//! #[provides]
//! pub fn graphql(queries: Arc<Queries>, changes: Arc<Changes>) -> GraphQl {
//!     GraphQl::new(Schema::build(queries, changes, EmptySubscription))
//! }
//! ```
//!
//! The application needs `async-graphql` among its own dependencies, because
//! the macros write its name. `scafra add graphql` does that.
//!
//! | Address | |
//! |---|---|
//! | `POST /graphql` | one query or mutation as JSON. With `Accept: text/event-stream` a subscription, as server-sent events |
//! | `GET /graphql/live` | a web socket for subscriptions, with the protocol `graphql-transport-ws` |
//! | `GET /graphql` | a page to try queries, in debug builds only |
//!
//! # Errors
//!
//! Return [`Answer`] from resolvers. `?` takes every error that a route can
//! answer, such as `AppError`, `DataError` and your own with
//! `#[derive(Problem)]`. The client gets the same as from a route: the text that
//! is meant for it, and `code` and `status` among the `extensions`.
//!
//! An error that comes in another way, with the `Result` of `async-graphql`, is
//! sent as `internal_error`, and its text is only in the log at level `debug`. A
//! fixed text, as in `Err("no more tickets".into())`, and `Error::new(text)` are
//! sent as they are.
//!
//! # Who may ask
//!
//! `/graphql` is a route like any other: with `security.enabled` a caller must
//! have signed in. To let everybody ask something, add `/graphql` and
//! `/graphql/live` to `security.permit_all`, and protect the rest with guards:
//!
//! ```ignore
//! #[graphql(guard = "SignedIn")]
//! async fn orders(&self) -> Answer<Vec<Order>> { ... }
//!
//! #[graphql(guard = "HasRole(\"editor\")")]
//! async fn publish(&self, id: i64) -> Answer<Book> { ... }
//! ```
//!
//! A resolver runs as the user, so `CurrentUser::current()`, `#[authorize]` on
//! what it calls, tenants and the audit log work as they do from a route.
//!
//! # Settings
//!
//! | Setting | Meaning | Default |
//! |---|---|---|
//! | `graphql.depth` | how deep a query may go | 15 |
//! | `graphql.complexity` | how many fields a query may have. `#[graphql(complexity = ...)]` counts a list as more | 500 |
//! | `graphql.introspection` | whether the schema can be read by a client | not in production |
//!
//! A query that asks for the rows of a list, and then for something of each,
//! reads the database once for each row. `DataLoader` of `async-graphql`, with
//! its feature `dataloader`, reads them together. Give it to the schema with
//! `Schema::build(...).data(...)`.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod errors;
mod guards;
#[doc(hidden)]
pub mod routes;
#[doc(hidden)]
pub mod schema;

use scafra::prelude::*;
use serde::{Deserialize, Serialize};

pub use async_graphql;
pub use errors::{Answer, Failure};
pub use guards::{HasRole, HasScope, SignedIn};
pub use routes::{GraphQlRoutes, GraphQlServer, Used};
pub use schema::{GraphQl, Live};

/// The section `graphql` of the configuration.
#[derive(Debug, Clone, Serialize, Deserialize, Config)]
#[config(prefix = "graphql")]
#[serde(default)]
pub struct GraphQlSettings {
    /// How deep a query may go.
    pub depth: usize,
    /// How many fields a query may have.
    pub complexity: usize,
    /// Whether a client can read the schema. Without it, everywhere but in
    /// production.
    pub introspection: Option<bool>,
}

impl Default for GraphQlSettings {
    fn default() -> Self {
        Self {
            depth: 15,
            complexity: 500,
            introspection: None,
        }
    }
}

scafra::module!();
