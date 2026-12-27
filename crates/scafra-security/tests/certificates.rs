//! Services that say who they are with a certificate.

use axum::{
    body::Body,
    http::{Request, StatusCode},
    routing::get,
    Router,
};
use scafra_foundation::PeerCertificate;
use scafra_security::{layer_with_route_policies, SecurityConfig};
use tower::ServiceExt;

fn application() -> Router {
    let config: SecurityConfig = serde_json::from_value(serde_json::json!({
        "enabled": true,
        "certificates": [{ "name": "spiffe://shop/orders", "roles": ["bookkeeper"] }],
    }))
    .unwrap();
    config.validate().unwrap();
    layer_with_route_policies(
        Router::new().route("/books", get(|| async { "books" })),
        config,
        Vec::new(),
    )
}

async fn ask(names: &[&str], headers: &[(&str, &str)]) -> StatusCode {
    let mut request = Request::get("/books");
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let mut request = request.body(Body::empty()).unwrap();
    if !names.is_empty() {
        let names = names.iter().map(|name| (*name).to_owned());
        request
            .extensions_mut()
            .insert(PeerCertificate::verified(names));
    }
    application().oneshot(request).await.unwrap().status()
}

#[tokio::test]
async fn only_a_known_name_is_a_login() {
    let orders = "spiffe://shop/orders";
    assert_eq!(ask(&[], &[]).await, StatusCode::UNAUTHORIZED);
    assert_eq!(ask(&[orders], &[]).await, StatusCode::OK);
    assert_eq!(ask(&["orders.shop", orders], &[]).await, StatusCode::OK);
    // Signed by the right authority, but nobody has said what it may do.
    let stranger = ask(&["spiffe://shop/orders/2"], &[]).await;
    assert_eq!(stranger, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_certificate_does_not_help_a_wrong_token_or_another_site() {
    let orders = &["spiffe://shop/orders"];
    let wrong = ask(orders, &[("authorization", "Bearer wrong")]).await;
    assert_eq!(wrong, StatusCode::UNAUTHORIZED);
    let elsewhere = ask(orders, &[("sec-fetch-site", "cross-site")]).await;
    assert_eq!(elsewhere, StatusCode::UNAUTHORIZED);
    let own = ask(orders, &[("sec-fetch-site", "same-origin")]).await;
    assert_eq!(own, StatusCode::OK);
}
