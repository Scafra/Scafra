//! A provider that lies. The keys in `keys/` are for this test and nothing else.
//!
//! What it does wrong is in the code that the browser brings back.

use std::{
    sync::OnceLock,
    time::{SystemTime, UNIX_EPOCH},
};

use jsonwebtoken::{Algorithm, EncodingKey, Header};
use scafra::{
    test::TestApp,
    web::axum::{
        http::StatusCode,
        response::{IntoResponse, Response},
        routing::{get, post},
        Form, Json, Router,
    },
};
use serde_json::{json, Value};

const ISSUER: &str = "http://127.0.0.1:18499";

/// Runs beside the tests, each of which has a runtime of its own.
fn provider() {
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        let listener = std::net::TcpListener::bind("127.0.0.1:18499").expect("the port is free");
        listener.set_nonblocking(true).expect("a listener");
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("a runtime");
            runtime.block_on(async {
                let listener = tokio::net::TcpListener::from_std(listener).expect("a listener");
                let routes = Router::new()
                    .route("/.well-known/openid-configuration", get(description))
                    .route("/keys", get(keys))
                    .route("/token", post(token));
                scafra::web::axum::serve(listener, routes)
                    .await
                    .expect("a server");
            });
        });
    });
}

async fn description() -> Json<Value> {
    Json(json!({
        "issuer": ISSUER,
        "authorization_endpoint": format!("{ISSUER}/login"),
        "token_endpoint": format!("{ISSUER}/token"),
        "jwks_uri": format!("{ISSUER}/keys"),
        "response_types_supported": ["code"],
        "subject_types_supported": ["public"],
        "id_token_signing_alg_values_supported": ["RS256"],
    }))
}

async fn keys() -> Json<Value> {
    Json(serde_json::from_str(include_str!("../keys/ours.json")).expect("keys"))
}

async fn token(Form(form): Form<Vec<(String, String)>>) -> Response {
    let code = form.iter().find(|(name, _)| name == "code");
    let (wrong, nonce) = code
        .and_then(|(_, code)| code.split_once('.'))
        .expect("a code of this test");
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("after 1970")
        .as_secs();
    let mut claims = json!({
        "iss": ISSUER, "aud": "shop", "sub": "7", "nonce": nonce,
        "preferred_username": "ada", "roles": ["clerk"], "iat": now, "exp": now + 300,
    });
    let (mut algorithm, mut key) = (
        Algorithm::RS256,
        EncodingKey::from_rsa_pem(include_bytes!("../keys/ours.pem")),
    );
    match wrong {
        "nothing" => {}
        "issuer" => claims["iss"] = json!("http://127.0.0.1:1"),
        "audience" => claims["aud"] = json!("another shop"),
        "time" => claims["exp"] = json!(now - 300),
        "nonce" => claims["nonce"] = json!("of another login"),
        "key" => key = EncodingKey::from_rsa_pem(include_bytes!("../keys/theirs.pem")),
        // The public key as if it were a shared secret.
        "algorithm" => {
            algorithm = Algorithm::HS256;
            key = Ok(EncodingKey::from_secret(include_bytes!(
                "../keys/ours.json"
            )));
        }
        "code" => {
            let answer = Json(json!({"error": "invalid_grant"}));
            return (StatusCode::BAD_REQUEST, answer).into_response();
        }
        "answer" => return "<h1>We are down</h1>".into_response(),
        "token" => {
            return Json(json!({"access_token": "a", "token_type": "Bearer"})).into_response();
        }
        other => panic!("what is {other}?"),
    }
    let header = Header {
        kid: (wrong != "algorithm").then(|| "ours".to_owned()),
        ..Header::new(algorithm)
    };
    let id = jsonwebtoken::encode(&header, &claims, &key.expect("a key")).expect("a token");
    Json(json!({"access_token": "a", "token_type": "Bearer", "id_token": id})).into_response()
}

#[scafra::test(config("oidc.issuer" = "http://127.0.0.1:18499"))]
async fn a_provider_that_lies_lets_nobody_in(app: TestApp) {
    provider();
    for (wrong, status) in [
        ("issuer", 400),
        ("audience", 400),
        ("time", 400),
        ("nonce", 400),
        ("key", 400),
        ("algorithm", 400),
        ("code", 400),
        ("answer", 502),
        ("token", 502),
        ("nothing", 303),
    ] {
        let shop = app.browser();
        let begin = shop.get("/login/oidc").await.assert_status(303);
        let address = begin.header("location").expect("the provider");
        let part = |name: &str| {
            let (_, rest) = address.split_once(name).expect("a part of the address");
            rest.split('&').next().unwrap_or_default().to_owned()
        };
        let (state, nonce) = (part("&state="), part("&nonce="));
        let back = format!("/login/oidc/callback?state={state}&code={wrong}.{nonce}");
        let answer = shop.get(&back).await;
        assert_eq!(answer.status, status, "{wrong}: {}", answer.text());
        assert!(!answer.text().contains("another shop"), "{}", answer.text());
        let orders = if wrong == "nothing" { 200 } else { 303 };
        assert_eq!(shop.get("/orders").await.status, orders, "{wrong}");
    }
}

#[scafra::test(config("oidc.issuer" = "http://127.0.0.1:1"))]
async fn a_provider_that_is_gone_is_said_without_details(app: TestApp) {
    let answer = app.browser().get("/login/oidc").await.assert_status(502);
    assert!(answer.text().contains("login_unavailable"));
    assert!(!answer.text().contains("127.0.0.1"), "{}", answer.text());
}
