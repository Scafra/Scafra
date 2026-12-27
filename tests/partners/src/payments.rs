//! Two services, and routes that use them.

use scafra::prelude::*;
use scafra_client::{http_client, ClientError, PublicWeb};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Schema)]
pub struct Payment {
    pub id: u32,
    pub amount: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Schema, Validate)]
pub struct NewPayment {
    #[validate(range(min = 1))]
    pub amount: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, Schema)]
pub struct Search {
    pub text: Option<String>,
    pub limit: Option<u32>,
}

#[http_client("payments")]
pub trait Payments {
    #[get("/payments/{id}")]
    async fn find(&self, id: u32) -> Result<Option<Json<Payment>>, ClientError>;

    #[get("/customers/{customer}/payments")]
    #[fallback(nothing)]
    async fn of(
        &self,
        customer: Path<String>,
        search: Query<Search>,
    ) -> Result<Json<Vec<Payment>>, ClientError>;

    #[post("/payments")]
    async fn create(&self, payment: Json<NewPayment>) -> Result<Json<Payment>, ClientError>;

    #[post("/payments/{id}/check")]
    #[version(2)]
    #[retry(attempts = 2, delay = "1ms")]
    async fn check(&self, id: u32) -> Result<NoContent, ClientError>;

    async fn nothing(
        &self,
        _customer: Path<String>,
        _search: Query<Search>,
        _error: ClientError,
    ) -> Result<Json<Vec<Payment>>, ClientError> {
        Ok(Json(Vec::new()))
    }
}

#[http_client]
pub trait Profiles {
    #[get("/me")]
    async fn me(&self) -> Result<String, ClientError>;
}

#[get("/payments/{id}")]
async fn find(payments: Arc<dyn Payments>, id: Path<u32>) -> Result<Json<Payment>> {
    payments.find(*id).await?.ok_or(AppError::NotFound)
}

#[get("/customers/{customer}")]
async fn of(
    payments: Arc<dyn Payments>,
    customer: Path<String>,
    search: Query<Search>,
) -> Result<Json<Vec<Payment>>> {
    Ok(payments.of(customer, search).await?)
}

#[post("/payments")]
async fn create(
    payments: Arc<dyn Payments>,
    payment: Valid<Json<NewPayment>>,
) -> Result<Created<Payment>> {
    let Json(payment) = payments.create(Json(payment.0)).await?;
    let place = format!("/payments/{}", payment.id);
    Ok(Created::new(payment).at(place))
}

#[post("/payments/{id}/check")]
async fn check(payments: Arc<dyn Payments>, id: Path<u32>) -> Result<NoContent> {
    Ok(payments.check(*id).await?)
}

#[get("/me")]
async fn me(profiles: Arc<dyn Profiles>) -> Result<String> {
    Ok(profiles.me().await?)
}

#[derive(Deserialize, Schema)]
pub struct Hook {
    url: String,
}

/// The address is written by a customer.
#[post("/hooks")]
async fn hook(web: Arc<PublicWeb>, hook: Json<Hook>) -> Result<String> {
    Ok(web.get(&hook.url)?.send().await?.text()?)
}
