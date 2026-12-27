mod components;
mod routes;

use scafra::web::axum::Router;
use tower_http::set_header::SetResponseHeaderLayer;

/// Around the whole application.
fn everywhere(router: Router) -> Router {
    router.layer(SetResponseHeaderLayer::overriding(
        scafra::web::axum::http::HeaderName::from_static("x-app"),
        scafra::web::axum::http::HeaderValue::from_static("showcase"),
    ))
}

#[scafra::main(modules(greeting_kit), layer = everywhere)]
async fn main() {}

#[cfg(test)]
mod tests;
