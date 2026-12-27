use scafra::prelude::*;
use serde_json::{json, Value};

use crate::{components::*, payments::Checkout};

#[get("/payments")]
async fn payments(checkout: Arc<Checkout>) -> Json<Vec<&'static str>> {
    Json(checkout.methods())
}

#[get("/sizes")]
async fn sizes(shop: Arc<Shop>) -> Json<(usize, usize, usize)> {
    Json(shop.sizes())
}

#[get("/mail")]
async fn mail(outbox: Arc<Outbox>) -> Json<Value> {
    Json(json!({"kind": outbox.mailer.kind(), "reports": outbox.reports.is_some()}))
}

#[get("/pair")]
async fn pair(pair: Arc<Pair>) -> Json<bool> {
    Json(pair.differ())
}

#[get("/render")]
async fn render(documents: Arc<Documents>) -> Result<Json<u32>> {
    let (first, second) = tokio::join!(documents.renderer.get(), documents.renderer.get());
    let (first, second) = (
        first.map_err(AppError::internal)?,
        second.map_err(AppError::internal)?,
    );
    assert!(Arc::ptr_eq(&first, &second));
    Ok(Json(first.0))
}

#[get("/tenant")]
async fn tenant(Scoped(tenant): Scoped<Tenant>, greeting: Scoped<Greeting>) -> Json<Value> {
    Json(json!({"number": tenant.number, "greeting": greeting.text()}))
}
