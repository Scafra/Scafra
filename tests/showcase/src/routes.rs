use std::collections::HashMap;

use greeting_kit::Greeter;
use scafra::{
    prelude::*,
    web::axum::{
        body::Bytes,
        extract::{Extension, Form, OriginalUri, RawQuery, Request},
        http::{Method, Uri},
        middleware::{from_fn, Next},
        Router,
    },
};
use serde::{Deserialize, Serialize};

use crate::components::{Addresses, Journal};

/// Greets a person.
///
/// Uses a component from another crate.
#[public]
#[get("/greet/{name}")]
pub async fn greet(greeter: Arc<dyn Greeter>, Path(name): Path<String>) -> String {
    greeter.greet(&name)
}

#[public]
#[get("/addresses")]
async fn addresses(addresses: Arc<Addresses>) -> String {
    addresses.all()
}

#[public]
#[get("/price/{name}")]
async fn price(prices: Arc<HashMap<String, u32>>, Path(name): Path<String>) -> Result<Json<u32>> {
    let price = prices
        .get(&name)
        .ok_or_else(|| Problem::new(404, "unknown_item"))?;
    Ok(Json(*price))
}

#[public]
#[get("/journal")]
async fn journal(journal: Arc<Journal>) -> Json<Vec<&'static str>> {
    Json(journal.0.lock().unwrap().clone())
}

/// No policy, so only signed-in users may see it.
#[get("/private")]
async fn private(user: CurrentUser) -> String {
    user.name().unwrap_or("someone").to_owned()
}

#[public]
#[get("/broken")]
async fn broken() -> Result<String> {
    Err(AppError::internal(std::io::Error::other("secret detail")))
}

#[public]
#[get("/panic")]
async fn panics() -> String {
    panic!("secret panic")
}

/// An ordinary Axum router. The security of the application applies to it.
#[router]
pub fn raw(journal: Arc<Journal>) -> Router {
    Router::new().route(
        "/raw",
        scafra::web::axum::routing::get(move || async move {
            journal.0.lock().unwrap().len().to_string()
        }),
    )
}

async fn mark(mut request: Request, next: Next) -> Response {
    request.extensions_mut().insert("from the layer");
    next.run(request).await
}

/// A layer on one route.
#[public]
#[layer(from_fn(mark))]
#[get("/marked")]
async fn marked(Extension(text): Extension<&'static str>) -> &'static str {
    text
}

#[controller("/methods", public)]
pub struct Methods {}

#[routes]
#[layer(from_fn(mark))]
impl Methods {
    #[get("/")]
    async fn get(&self, Extension(text): Extension<&'static str>) -> String {
        format!("get {text}")
    }
    #[post("/")]
    async fn post(&self, body: Bytes) -> String {
        format!("post {}", body.len())
    }
    #[put("/")]
    async fn put(&self, body: String) -> String {
        format!("put {body}")
    }
    #[patch("/")]
    async fn patch(&self, Form(form): Form<HashMap<String, String>>) -> String {
        format!("patch {}", form["a"])
    }
    #[delete("/")]
    async fn delete(&self) -> NoContent {
        NoContent
    }
    #[head("/only")]
    async fn head(&self) -> [(&'static str, &'static str); 1] {
        [("x-head", "yes")]
    }
    #[options("/only")]
    async fn options(&self, method: Method, uri: Uri, original: OriginalUri) -> String {
        format!("{method} {uri} {}", original.0)
    }
    #[get("/query")]
    async fn query(&self, headers: HeaderMap, RawQuery(query): RawQuery) -> String {
        format!("{} {}", headers.len(), query.unwrap_or_default())
    }
}

#[derive(Debug, Serialize, Deserialize, Validate, Schema)]
#[serde(rename_all = "camelCase")]
pub struct Signup {
    #[validate(length(min = 2, max = 5))]
    display_name: String,
    #[validate(email)]
    email: Option<String>,
    #[validate(pattern = "^[A-Z]{2}$")]
    country: String,
    #[validate(required)]
    age: Option<u8>,
    #[validate(nested)]
    addresses: Vec<Address>,
    #[validate(custom = not_admin)]
    role: String,
}

#[derive(Debug, Serialize, Deserialize, Validate, Schema)]
struct Address {
    #[validate(length(min = 1))]
    street: String,
}

fn not_admin(role: &str) -> std::result::Result<(), &'static str> {
    if role == "admin" {
        Err("must not be admin")
    } else {
        Ok(())
    }
}

#[derive(Debug, Deserialize, Validate, Schema)]
struct Filter {
    #[validate(range(min = 1, max = 10))]
    limit: u32,
}

#[public]
#[post("/signup")]
async fn signup(
    Valid(filter): Valid<Query<Filter>>,
    Valid(signup): Valid<Json<Signup>>,
) -> Created<Signup> {
    let _ = filter.limit;
    Created::new(signup)
}
