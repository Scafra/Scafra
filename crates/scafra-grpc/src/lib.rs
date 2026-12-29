#![forbid(unsafe_code)]
#![warn(missing_docs)]
//! gRPC with [tonic], on the same port as the other routes.
//!
//! ```ignore
//! pub mod stock {
//!     tonic::include_proto!("stock.v1");
//! }
//!
//! #[service]
//! pub struct StockApi {
//!     items: Arc<dyn Items>,
//! }
//!
//! #[tonic::async_trait]
//! impl stock::stock_server::Stock for StockApi {
//!     async fn find(&self, request: tonic::Request<FindItem>) -> Result<tonic::Response<Item>, Status> {
//!         let item = self.items.get(&request.get_ref().id).await.or_status()?;
//!         Ok(tonic::Response::new(item.into()))
//!     }
//! }
//!
//! #[router]
//! fn grpc(stock: Arc<StockApi>) -> Router {
//!     scafra_grpc::routes(StockServer::from_arc(stock))
//! }
//! ```
//!
//! A gRPC call is a request like any other:
//!
//! - A caller must have signed in when `security.enabled` is `true`. Take the
//!   user from [`CurrentUser::current`](scafra::CurrentUser::current), and write
//!   `#[authorize(...)]` on what the service calls. A stream of an answer knows
//!   the user too, and ends with `UNAUTHENTICATED` when the login runs out (see
//!   `server.login_expiry`).
//! - It is in the traces, the metrics and the log, with the path of the method.
//! - [`OrStatus`] turns the errors of the application into a [`tonic::Status`]. Reasons
//!   that a client must not know are in the log only.
//!
//! `grpc.health.v1.Health` answers without a login. It says `SERVING` when
//! `/ready` would answer `UP`.
//!
//! # Clients
//!
//! ```yaml
//! grpc:
//!   clients:
//!     stock: { url: "https://stock.example.com", timeout_ms: 2000 }
//! ```
//!
//! ```ignore
//! #[provides]
//! pub fn stock(clients: GrpcClients) -> Result<StockClient<GrpcChannel>, GrpcSettingsError> {
//!     Ok(StockClient::new(clients.channel("stock")?))
//! }
//! ```
//!
//! Calls continue the trace, and `forward_token: true` sends the token of the
//! caller on. Put `#[retry]` and `#[circuit_breaker]` on the function that calls.
//!
//! In a test, `StockClient::new(app.as_user("ada").service())` calls the
//! application without a network.

mod carried;
pub mod clients;
pub mod health;
mod status;

pub use clients::{GrpcChannel, GrpcClients, GrpcSettings, GrpcSettingsError, OneGrpcClient};
use scafra::{extension::Extension, prelude::*, web::axum::Router};
pub use status::{to_error, OrStatus};
pub use tonic;
use tonic::{body::Body, server::NamedService};

/// The routes of one service, for a function with `#[router]`. Use `merge` for
/// more of them.
pub fn routes<S>(service: S) -> Router
where
    S: tower::Service<
            http::Request<Body>,
            Response = http::Response<Body>,
            Error = std::convert::Infallible,
        > + NamedService
        + Clone
        + Send
        + Sync
        + 'static,
    S::Future: Send + 'static,
{
    tonic::service::Routes::new(service)
        .into_axum_router()
        .reset_fallback()
        .layer(scafra::web::axum::middleware::from_fn(carried::carry))
}

/// Used unless the application provides its own.
#[provides(default)]
pub fn grpc_clients(settings: Settings<GrpcSettings>, extension: Extension) -> GrpcClients {
    GrpcClients::new((*settings).clone(), extension.is_production())
}

scafra::module!();
