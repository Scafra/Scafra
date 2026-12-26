//! The standard health service, which load balancers and Kubernetes ask.

use std::{pin::Pin, time::Duration};

use scafra::{
    extension::Extension,
    prelude::*,
    web::axum::{extract::Request, response::Response},
};
use tokio_stream::{Stream, StreamExt};
use tonic::Status;
use tonic_health::pb::{
    health_check_response::ServingStatus,
    health_server::{Health, HealthServer},
    HealthCheckRequest, HealthCheckResponse,
};
use tower::ServiceExt;

/// How often `Watch` looks.
const EVERY: Duration = Duration::from_secs(5);

/// Answers for the whole application, whichever service is asked for.
#[derive(Clone)]
struct Answers(Extension);

impl Answers {
    async fn now(&self) -> ServingStatus {
        if self.0.is_ready().await {
            ServingStatus::Serving
        } else {
            ServingStatus::NotServing
        }
    }
}

fn answer(status: ServingStatus) -> HealthCheckResponse {
    HealthCheckResponse {
        status: status.into(),
    }
}

#[tonic::async_trait]
impl Health for Answers {
    async fn check(
        &self,
        _: tonic::Request<HealthCheckRequest>,
    ) -> Result<tonic::Response<HealthCheckResponse>, Status> {
        Ok(tonic::Response::new(answer(self.now().await)))
    }

    type WatchStream = Pin<Box<dyn Stream<Item = Result<HealthCheckResponse, Status>> + Send>>;

    /// Sends the state, and every change of it.
    async fn watch(
        &self,
        _: tonic::Request<HealthCheckRequest>,
    ) -> Result<tonic::Response<Self::WatchStream>, Status> {
        let answers = self.clone();
        let mut last = None;
        let states = tokio_stream::iter(std::iter::repeat(())).then(move |()| {
            let answers = answers.clone();
            let first = last.is_none();
            last = Some(());
            async move {
                if !first {
                    answers.0.sleep(EVERY).await;
                }
                answers.now().await
            }
        });
        let mut sent = None;
        let changes = states.filter_map(move |state| {
            (sent.replace(state) != Some(state)).then(|| Ok(answer(state)))
        });
        Ok(tonic::Response::new(Box::pin(changes)))
    }
}

/// `grpc.health.v1.Health`.
#[controller("/grpc.health.v1.Health", public)]
pub struct GrpcHealth {
    extension: Extension,
}

#[routes]
impl GrpcHealth {
    #[post("/{method}")]
    async fn call(&self, request: Request) -> Response {
        let answers = HealthServer::new(Answers(self.extension.clone()));
        match answers.oneshot(request).await {
            Ok(response) => response.map(scafra::web::axum::body::Body::new),
            Err(error) => match error {},
        }
    }
}
