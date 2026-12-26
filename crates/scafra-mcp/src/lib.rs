//! Lets AI agents call chosen functions, with the Model Context Protocol (MCP).
//!
//! ```ignore
//! #[derive(Deserialize, Schema, Validate)]
//! pub struct OrderNumber {
//!     /// The number on the receipt.
//!     #[validate(range(min = 1))]
//!     pub number: i64,
//! }
//!
//! /// Finds an order by its number.
//! #[tool(read_only)]
//! async fn find_order(input: &OrderNumber, orders: Arc<dyn Orders>) -> Result<Json<Order>> {
//!     Ok(Json(orders.get(&input.number).await?))
//! }
//! ```
//!
//! An agent connects to `POST /mcp`. It sees the functions with `#[tool]`, and
//! nothing else of the application. The comment says what the tool is for, so it
//! is not optional. The first argument is what the agent sends, checked like the
//! body of a route, and [`Nothing`] is for a tool that needs nothing. The other
//! arguments are components. The answer is anything that a route can return.
//!
//! | Option | Meaning |
//! |---|---|
//! | `name = "..."` | the name for agents; otherwise that of the function |
//! | `read_only` | changes nothing, so an agent can call it without asking |
//! | `destructive` | removes or overwrites something |
//! | `idempotent` | a second call with the same input does nothing more |
//! | `roles("admin")` | the caller has one of these roles |
//! | `scopes("orders:read")` | the token has all of these scopes |
//!
//! # Who may call
//!
//! - `/mcp` is a route like any other. With `security.enabled` a caller must have
//!   signed in, with a token, an API key or what else the application accepts.
//! - A tool that asks for a role or a scope that the caller has not is neither
//!   listed nor called.
//! - The tool runs as the user. `#[authorize(...)]` on it, or on what it calls,
//!   works as from a route, and so do tenants and the audit log.
//! - `#[limits(...)]` is for routes. `server.rate_limit` covers `/mcp` too.
//! - A web page cannot call it, unless its origin is in
//!   `server.cors.allowed_origins`.
//!
//! An agent can be misled by what it reads. Give it a user of its own with few
//! rights, and leave out `read_only` when a tool changes something: programs for
//! agents ask a person before they call such a tool.
//!
//! | Setting | Meaning | Default |
//! |---|---|---|
//! | `mcp.enabled` | whether agents outside can call the tools at `/mcp` | `true` |
//! | `mcp.instructions` | tells agents how to use the tools together | |
//! | `mcp.address` | what the application is called from outside, such as `https://shop.example.com` | |
//! | `mcp.authorization_server` | where a user signs in, such as `https://login.example.com/realms/shop` | |
//!
//! With the last two, agents find out by themselves where a user signs in:
//! `/.well-known/oauth-protected-resource` says it, as in RFC 9728. The tokens
//! of that provider are checked as for every route, with `security.jwt`.
//!
//! Versions 2026-07-28 and 2025-03-26 to 2025-11-25 of the protocol work. Each
//! call is a request of its own, so any instance can answer it.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod protocol;
pub mod routes;
pub mod tools;

use scafra::{extension::Extension, prelude::*};
use serde::{Deserialize, Serialize};

pub use scafra_macros::tool;
pub use tools::{Hints, Tools};

/// The section `mcp` of the configuration.
#[derive(Debug, Clone, Serialize, Deserialize, Config)]
#[config(prefix = "mcp")]
#[serde(default)]
pub struct McpSettings {
    /// Whether agents outside can call the tools. Turn it off when only the
    /// application itself gives them to a language model, with `scafra-ai`.
    pub enabled: bool,
    /// Tells agents how to use the tools together.
    pub instructions: Option<String>,
    /// What the application is called from outside, such as
    /// `https://shop.example.com`.
    pub address: Option<String>,
    /// Where a user signs in: the issuer of the tokens that `security.jwt`
    /// accepts.
    pub authorization_server: Option<String>,
}

impl Default for McpSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            instructions: None,
            address: None,
            authorization_server: None,
        }
    }
}

/// The input of a tool that needs none.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, Schema)]
#[serde(deny_unknown_fields)]
pub struct Nothing {}

/// Used unless the application provides its own.
#[provides(default, keep)]
pub fn tools(extension: Extension) -> Tools {
    let tools = Tools::default();
    let checked = tools.clone();
    extension.before_start("mcp", async move { checked.check() });
    tools
}

/// Used by `#[tool]`.
#[doc(hidden)]
pub mod __private {
    pub use crate::tools::{probe, Function};
}

scafra::module!();
