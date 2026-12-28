//! gRPC on the same port.

use std::pin::Pin;

use scafra::{prelude::*, web::axum::Router};
use scafra_grpc::{GrpcChannel, GrpcClients, GrpcSettingsError, OrStatus};
use tokio_stream::{Stream, StreamExt};
use tonic::{Request, Response, Status};

pub mod api {
    tonic::include_proto!("shelf.v1");
}

use api::{
    shelf_client::ShelfClient,
    shelf_server::{Shelf, ShelfServer},
    AllItems, FindItem, Item,
};

#[service]
pub struct Shelves {
    keeper: Arc<Keeper>,
}

#[service]
pub struct Keeper {}

fn may_clear(user: &CurrentUser) -> bool {
    user.has_role("keeper")
}

impl Keeper {
    pub async fn amount(&self, name: &str) -> Result<i64, DataError> {
        match name {
            "apples" => Ok(3),
            _ => Err(DataError::NotFound),
        }
    }

    #[authorize(may_clear())]
    pub async fn clear(&self) -> Result<()> {
        Ok(())
    }
}

#[tonic::async_trait]
impl Shelf for Shelves {
    async fn find(&self, request: Request<FindItem>) -> Result<Response<Item>, Status> {
        let name = request.into_inner().name;
        let amount = self.keeper.amount(&name).await.or_status()?;
        let user = CurrentUser::current();
        let user = user.as_ref().and_then(CurrentUser::name);
        Ok(Response::new(Item {
            name,
            amount,
            seen_by: user.unwrap_or_default().to_owned(),
        }))
    }

    type AllStream = Pin<Box<dyn Stream<Item = Result<Item, Status>> + Send>>;

    async fn all(&self, _: Request<AllItems>) -> Result<Response<Self::AllStream>, Status> {
        // Each item is made when the client reads it, after this function.
        let items = tokio_stream::iter(0..3).map(|amount| {
            let user = CurrentUser::current();
            let user = user.as_ref().and_then(CurrentUser::name);
            Ok(Item {
                name: format!("item {amount}"),
                amount,
                seen_by: user.unwrap_or_default().to_owned(),
            })
        });
        Ok(Response::new(Box::pin(items)))
    }

    async fn clear(&self, _: Request<AllItems>) -> Result<Response<AllItems>, Status> {
        self.keeper.clear().await.or_status()?;
        Ok(Response::new(AllItems {}))
    }
}

#[router]
fn shelf(shelves: Arc<Shelves>) -> Router {
    scafra_grpc::routes(ShelfServer::from_arc(shelves))
}

#[provides]
pub fn neighbour(clients: Arc<GrpcClients>) -> Result<ShelfClient<GrpcChannel>, GrpcSettingsError> {
    Ok(ShelfClient::new(clients.channel("neighbour")?))
}

#[get("/neighbour/{name}")]
#[public]
async fn ask(
    #[inject] neighbour: ShelfClient<GrpcChannel>,
    Path(name): Path<String>,
) -> Result<Json<i64>> {
    let mut neighbour = neighbour;
    let item = neighbour.find(FindItem { name }).await;
    let item = item.map_err(scafra_grpc::to_error)?;
    Ok(Json(item.into_inner().amount))
}

#[cfg(test)]
mod tests {
    use scafra::test::TestApp;
    use tonic::{transport::Channel, Code};
    use tonic_health::pb::{
        health_check_response::ServingStatus, health_client::HealthClient, HealthCheckRequest,
    };

    use super::*;

    fn apples() -> FindItem {
        FindItem {
            name: "apples".to_owned(),
        }
    }

    #[scafra::test]
    async fn grpc_has_the_users_and_the_errors_of_the_application(app: TestApp) {
        let mut ada = ShelfClient::new(app.as_user("ada").service());
        let item = ada.find(apples()).await.expect("an item").into_inner();
        assert_eq!((item.amount, &*item.seen_by), (3, "ada"));
        let missing = ada.find(FindItem::default()).await.expect_err("nothing");
        assert_eq!(missing.code(), Code::NotFound);
        assert_eq!(missing.message(), "resource not found");
        let mut items = ada.all(AllItems {}).await.expect("items").into_inner();
        let mut count = 0;
        while let Some(item) = items.message().await.expect("an item") {
            assert_eq!(item.seen_by, "ada", "the stream knows the user");
            count += 1;
        }
        assert_eq!(count, 3);

        let refused = ada.clear(AllItems {}).await.expect_err("no");
        assert_eq!(refused.code(), Code::PermissionDenied);
        let keeper = app.as_user("kim").with_roles(["keeper"]);
        let mut keeper = ShelfClient::new(keeper.service());
        keeper.clear(AllItems {}).await.expect("cleared");

        let mut nobody = ShelfClient::new(app.service());
        let refused = nobody.find(apples()).await.expect_err("no");
        assert_eq!(refused.code(), Code::Unauthenticated);
    }

    #[scafra::test(server)]
    async fn grpc_works_over_the_network_beside_http(app: TestApp) {
        let ada = app.as_user("ada").with_roles(["member"]);
        let key: serde_json::Value = ada.post("/keys").await.json();
        let key = key["secret"].as_str().expect("a secret").to_owned();
        let address = format!("http://{}", app.address());
        let channel = Channel::from_shared(address).expect("an address");
        let channel = channel.connect().await.expect("a connection");

        let mut shelf = ShelfClient::new(channel.clone());
        let refused = shelf.find(apples()).await.expect_err("no");
        assert_eq!(refused.code(), Code::Unauthenticated);
        let mut request = Request::new(apples());
        let key = key.parse().expect("a header");
        request.metadata_mut().insert("x-api-key", key);
        let item = shelf.find(request).await.expect("an item").into_inner();
        assert_eq!((item.amount, &*item.seen_by), (3, "ada"));

        // For a load balancer, without a login.
        let mut health = HealthClient::new(channel);
        let ask = HealthCheckRequest::default();
        let state = health.check(ask.clone()).await.expect("an answer");
        let serving = i32::from(ServingStatus::Serving);
        assert_eq!(state.into_inner().status, serving);
        let mut states = health.watch(ask).await.expect("states").into_inner();
        let first = states.message().await.expect("a state").expect("one");
        assert_eq!(first.status, serving);
    }

    #[scafra::test]
    async fn a_neighbour_that_is_away_is_no_fault_of_the_client(app: TestApp) {
        app.get("/neighbour/apples").await.assert_status(503);
    }
}
