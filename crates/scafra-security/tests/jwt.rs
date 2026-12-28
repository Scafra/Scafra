#![cfg(feature = "jwt")]

use axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
    routing::get,
    Router,
};
use jsonwebtoken::{encode, Algorithm, EncodingKey, Header};
use scafra_security::{layer, JwtConfig, SecurityConfig};
use serde_json::{json, Value};
use tower::ServiceExt;

const JWT_SECRET: &str = "jwt-sentinel-secret";
const WRONG_SECRET: &str = "other-test-signing-secret";
const ISSUER: &str = "https://issuer.test";
const AUDIENCE: &str = "scafra-api";

fn token(claims: Value, secret: &str) -> String {
    encode(
        &Header::default(),
        &claims,
        &EncodingKey::from_secret(secret.as_bytes()),
    )
    .expect("test JWT should encode")
}

fn router() -> Router {
    layer(
        Router::new().route("/resource", get(|| async { "authorized" })),
        SecurityConfig {
            enabled: true,
            jwt: JwtConfig {
                enabled: true,
                secret: Some(JWT_SECRET.to_owned()),
                issuer_uri: Some(ISSUER.to_owned()),
                audiences: vec![AUDIENCE.to_owned()],
                required_scopes: vec!["profile.read".to_owned()],
                ..JwtConfig::default()
            },
            ..SecurityConfig::default()
        },
    )
}

async fn send(router: &Router, credential: Option<&str>) -> (StatusCode, String) {
    let mut request = Request::builder().uri("/resource");
    if let Some(credential) = credential {
        request = request.header("authorization", format!("Bearer {credential}"));
    }
    let response = router
        .clone()
        .oneshot(request.body(Body::empty()).expect("request should build"))
        .await
        .expect("router should respond");
    let status = response.status();
    let body = to_bytes(response.into_body(), 1024)
        .await
        .expect("response body should be readable");
    (status, String::from_utf8_lossy(&body).into_owned())
}

fn claims(expiration: Option<usize>, issuer: &str, audience: &str, scope: &str) -> Value {
    let mut claims = json!({
        "iss": issuer,
        "aud": audience,
        "scope": scope
    });
    if let Some(expiration) = expiration {
        claims["exp"] = json!(expiration);
    }
    claims
}

#[tokio::test]
async fn hs256_validation_checks_signature_issuer_audience_and_expiration() {
    let router = router();
    let valid = token(
        claims(Some(4_000_000_000), ISSUER, AUDIENCE, "profile.read"),
        JWT_SECRET,
    );
    let (status, body) = send(&router, Some(&valid)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body == "authorized");

    let invalid = [
        Some(token(
            claims(Some(4_000_000_000), ISSUER, AUDIENCE, "profile.read"),
            WRONG_SECRET,
        )),
        Some(token(
            claims(
                Some(4_000_000_000),
                "https://wrong-issuer.test",
                AUDIENCE,
                "profile.read",
            ),
            JWT_SECRET,
        )),
        Some(token(
            claims(
                Some(4_000_000_000),
                ISSUER,
                "wrong-audience",
                "profile.read",
            ),
            JWT_SECRET,
        )),
        Some(token(
            claims(Some(1), ISSUER, AUDIENCE, "profile.read"),
            JWT_SECRET,
        )),
        Some(token(
            claims(None, ISSUER, AUDIENCE, "profile.read"),
            JWT_SECRET,
        )),
        Some("not-a-jwt".to_owned()),
        None,
    ];
    for credential in invalid {
        let (status, body) = send(&router, credential.as_deref()).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert!(!body.contains(JWT_SECRET));
        assert!(!body.contains(WRONG_SECRET));
        assert!(!body.contains("not-a-jwt"));
    }
}

#[tokio::test]
async fn valid_jwt_without_configured_scope_is_forbidden() {
    let router = router();
    let missing_scope = token(
        claims(Some(4_000_000_000), ISSUER, AUDIENCE, "profile.write"),
        JWT_SECRET,
    );
    let (status, body) = send(&router, Some(&missing_scope)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(!body.contains(JWT_SECRET));
    assert!(!body.contains(&missing_scope));
}

#[tokio::test]
async fn direct_middleware_rejects_invalid_jwt_configuration() {
    let config = SecurityConfig {
        enabled: true,
        jwt: JwtConfig {
            enabled: true,
            secret: Some(String::new()),
            issuer_uri: Some(ISSUER.to_owned()),
            audiences: vec![AUDIENCE.to_owned()],
            ..JwtConfig::default()
        },
        ..SecurityConfig::default()
    };
    let router = layer(
        Router::new().route("/resource", get(|| async { "authorized" })),
        config,
    );
    let empty_secret_token = token(
        claims(Some(4_000_000_000), ISSUER, AUDIENCE, "profile.read"),
        "",
    );

    let (status, body) = send(&router, Some(&empty_secret_token)).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(!body.contains(&empty_secret_token));
}

#[tokio::test]
async fn local_secret_mode_rejects_algorithms_other_than_hs256() {
    let mut header = Header::new(Algorithm::HS512);
    header.kid = Some("jwt-sentinel-kid".to_owned());
    let token = encode(
        &header,
        &claims(Some(4_000_000_000), ISSUER, AUDIENCE, "profile.read"),
        &EncodingKey::from_secret(JWT_SECRET.as_bytes()),
    )
    .expect("test JWT should encode");

    let (status, body) = send(&router(), Some(&token)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(!body.contains(&token));
    assert!(!body.contains(JWT_SECRET));
}

#[tokio::test]
async fn explicit_clock_skew_changes_expiry_and_not_before_acceptance() {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    for claim in [
        json!({ "exp": now - 20 }),
        json!({ "exp": now + 3600, "nbf": now + 20 }),
    ] {
        let credential = token(claim, JWT_SECRET);
        for (leeway, expected) in [(0, StatusCode::UNAUTHORIZED), (60, StatusCode::OK)] {
            let router = layer(
                Router::new().route("/resource", get(|| async { "authorized" })),
                SecurityConfig {
                    enabled: true,
                    jwt: JwtConfig {
                        enabled: true,
                        secret: Some(JWT_SECRET.to_owned()),
                        leeway_seconds: leeway,
                        ..Default::default()
                    },
                    ..Default::default()
                },
            );
            assert_eq!(send(&router, Some(&credential)).await.0, expected);
        }
    }
}

#[tokio::test]
async fn a_token_that_leaves_out_what_is_checked_is_refused() {
    let whole = claims(Some(4_102_444_800), ISSUER, AUDIENCE, "profile.read");
    let router = router();
    let status = |claims: Value| {
        let router = router.clone();
        async move { send(&router, Some(&token(claims, JWT_SECRET))).await.0 }
    };
    assert_eq!(status(whole.clone()).await, StatusCode::OK);
    for name in ["iss", "aud", "exp"] {
        let mut without = whole.clone();
        without.as_object_mut().expect("an object").remove(name);
        assert_eq!(status(without).await, StatusCode::UNAUTHORIZED, "{name}");
    }
    let unreadable = [
        ("iss", json!({ "name": ISSUER })),
        ("iss", Value::Null),
        ("aud", json!(7)),
        ("aud", json!([])),
        ("exp", json!("4102444800")),
        ("nbf", json!("4102444800")),
        ("nbf", json!([1])),
    ];
    for (name, value) in unreadable {
        let mut wrong = whole.clone();
        wrong[name] = value.clone();
        assert_eq!(
            status(wrong).await,
            StatusCode::UNAUTHORIZED,
            "{name}: {value}"
        );
    }
}

// `jsonwebtoken` passes over a time below 0 or from 2^64 on. A token that
// begins later is refused all the same, and also the second time it comes.
#[tokio::test]
async fn a_token_that_begins_later_is_refused_however_the_time_is_written() {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("a time")
        .as_secs();
    let router = router();
    let status = |begins: Value| {
        let router = router.clone();
        let mut claims = claims(Some(4_102_444_800), ISSUER, AUDIENCE, "profile.read");
        claims["nbf"] = begins;
        async move {
            let token = token(claims, JWT_SECRET);
            let first = send(&router, Some(&token)).await.0;
            let again = send(&router, Some(&token)).await.0;
            assert_eq!(first, again, "a remembered token answers the same");
            first
        }
    };
    let later: [Value; 5] = [
        serde_json::from_str("18446744073709551616").expect("2^64"),
        serde_json::from_str("99999999999999999999999").expect("a number"),
        serde_json::from_str("55000000000000819855292033E00000000000").expect("a number"),
        json!(1e25),
        json!(now as f64 + 3600.5),
    ];
    for begins in later {
        assert_eq!(
            status(begins.clone()).await,
            StatusCode::UNAUTHORIZED,
            "nbf {begins}"
        );
    }
    // A time with a fraction is a time (RFC 7519), and one that has passed is good.
    for begins in [json!(1_000_000_000.5), json!(now - 10), json!(-1)] {
        assert_eq!(status(begins.clone()).await, StatusCode::OK, "nbf {begins}");
    }
}

#[tokio::test]
async fn a_remembered_token_ends_when_it_says_and_another_signature_does_not_pass() {
    for remember in [0, 1000] {
        // Read for each round: the round before waits four seconds.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("a time")
            .as_secs();
        let jwt = JwtConfig {
            enabled: true,
            secret: Some(JWT_SECRET.to_owned()),
            leeway_seconds: 0,
            remember,
            ..Default::default()
        };
        let config = SecurityConfig {
            enabled: true,
            jwt,
            ..Default::default()
        };
        let resource = Router::new().route("/resource", get(|| async { "authorized" }));
        let router = layer(resource, config);
        let good = token(json!({"sub": "ada", "exp": now + 3}), JWT_SECRET);
        for _ in 0..3 {
            assert_eq!(send(&router, Some(&good)).await.0, StatusCode::OK);
        }
        let (rest, signature) = good.rsplit_once('.').expect("a signature");
        let first = if signature.starts_with('A') { "B" } else { "A" };
        let forged = format!("{rest}.{first}{}", &signature[1..]);
        assert_eq!(
            send(&router, Some(&forged)).await.0,
            StatusCode::UNAUTHORIZED
        );
        tokio::time::sleep(std::time::Duration::from_millis(4100)).await;
        assert_eq!(send(&router, Some(&good)).await.0, StatusCode::UNAUTHORIZED);
    }
}

/// A web socket that a token opened is closed when the token runs out.
#[tokio::test]
async fn a_user_of_a_token_knows_when_it_runs_out() {
    let expires = || async {
        let user = scafra_security::CurrentUser::current().expect("a user");
        let ends = user.expires().expect("an end");
        let ends = ends.duration_since(std::time::UNIX_EPOCH).expect("a time");
        format!("{:.1}", ends.as_secs_f64())
    };
    let router = layer(
        Router::new().route("/resource", get(expires)),
        SecurityConfig {
            enabled: true,
            jwt: JwtConfig {
                enabled: true,
                secret: Some(JWT_SECRET.to_owned()),
                leeway_seconds: 30,
                ..Default::default()
            },
            ..Default::default()
        },
    );
    for (exp, ends) in [
        (json!(4_000_000_000_u64), "4000000030.0"),
        (json!(4_000_000_000.5), "4000000030.5"),
    ] {
        let credential = token(json!({ "exp": exp }), JWT_SECRET);
        // Also when the token is remembered from the first time.
        for _ in 0..2 {
            assert_eq!(
                send(&router, Some(&credential)).await,
                (StatusCode::OK, ends.to_owned())
            );
        }
    }
}
