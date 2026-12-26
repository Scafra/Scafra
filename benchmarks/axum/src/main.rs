//! The same application written by hand with Axum: what Scafra may cost.

use std::time::{Duration, Instant};

use askama::Template;
use axum::{
    extract::{DefaultBodyLimit, MatchedPath, Path, Request, State},
    http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{Html, Response},
    routing::{get, put},
    Json, Router,
};
use jsonwebtoken::{Algorithm, DecodingKey, Validation};
use serde::{Deserialize, Serialize};
use sqlx::{postgres::PgPoolOptions, PgPool};
use tower::ServiceBuilder;
use tower_http::{
    catch_panic::CatchPanicLayer,
    compression::CompressionLayer,
    request_id::{MakeRequestUuid, PropagateRequestIdLayer, SetRequestIdLayer},
    set_header::SetResponseHeaderLayer,
    timeout::TimeoutLayer,
    trace::TraceLayer,
};

#[derive(Clone)]
struct App {
    pool: PgPool,
    key: DecodingKey,
}

#[derive(Serialize)]
struct Greeting {
    message: String,
}

async fn json(Path(name): Path<String>) -> Json<Greeting> {
    Json(Greeting {
        message: format!("Hello, {name}!"),
    })
}

#[derive(Serialize, sqlx::FromRow)]
struct Product {
    id: i64,
    name: String,
    price: i64,
    stock: i64,
}

fn failed(error: sqlx::Error) -> StatusCode {
    eprintln!("{error}");
    StatusCode::INTERNAL_SERVER_ERROR
}

async fn read(State(app): State<App>, Path(id): Path<i64>) -> Result<Json<Product>, StatusCode> {
    let product = sqlx::query_as("select id, name, price, stock from products where id = $1")
        .bind(id)
        .fetch_optional(&app.pool)
        .await
        .map_err(failed)?;
    product.map(Json).ok_or(StatusCode::NOT_FOUND)
}

#[derive(Deserialize)]
struct Change {
    change: i64,
}

async fn write(
    State(app): State<App>,
    Path(id): Path<i64>,
    Json(input): Json<Change>,
) -> Result<Json<Product>, StatusCode> {
    if !(-100..=100).contains(&input.change) {
        return Err(StatusCode::BAD_REQUEST);
    }
    let product = sqlx::query_as(
        "update products set stock = stock + $1 where id = $2 returning id, name, price, stock",
    )
    .bind(input.change)
    .bind(id)
    .fetch_optional(&app.pool)
    .await
    .map_err(failed)?;
    product.map(Json).ok_or(StatusCode::NOT_FOUND)
}

#[derive(Template)]
#[template(path = "products.html")]
struct ProductsPage {
    products: Vec<Product>,
}

async fn page(State(app): State<App>) -> Result<Html<String>, StatusCode> {
    let products =
        sqlx::query_as("select id, name, price, stock from products order by id limit 20")
            .fetch_all(&app.pool)
            .await
            .map_err(failed)?;
    let page = ProductsPage { products }.render();
    page.map(Html)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

#[derive(Deserialize)]
struct Claims {
    sub: String,
    #[serde(default)]
    roles: Vec<String>,
}

#[derive(Serialize)]
struct Me {
    name: String,
    editor: bool,
}

async fn me(State(app): State<App>, headers: HeaderMap) -> Result<Json<Me>, StatusCode> {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok()?.strip_prefix("Bearer "))
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let mut validation = Validation::new(Algorithm::HS256);
    validation.validate_nbf = true;
    let claims = jsonwebtoken::decode::<Claims>(token, &app.key, &validation)
        .map_err(|_| StatusCode::UNAUTHORIZED)?
        .claims;
    Ok(Json(Me {
        editor: claims.roles.iter().any(|role| role == "editor"),
        name: claims.sub,
    }))
}

/// What Scafra puts around every route without being asked, with the layers
/// that people use for it.
fn protected(router: Router) -> Router {
    let header = |name: &'static str, value: &'static str| {
        SetResponseHeaderLayer::if_not_present(
            HeaderName::from_static(name),
            HeaderValue::from_static(value),
        )
    };
    router.route_layer(middleware::from_fn(measured)).layer(
        ServiceBuilder::new()
            .layer(SetRequestIdLayer::x_request_id(MakeRequestUuid))
            .layer(
                TraceLayer::new_for_http().make_span_with(|request: &Request| {
                    let id = request.headers().get("x-request-id");
                    tracing::info_span!(
                        "request",
                        method = %request.method(),
                        path = request.uri().path(),
                        request_id = id.and_then(|id| id.to_str().ok()),
                    )
                }),
            )
            .layer(PropagateRequestIdLayer::x_request_id())
            .layer(header("x-content-type-options", "nosniff"))
            .layer(header("x-frame-options", "DENY"))
            .layer(header("referrer-policy", "no-referrer"))
            .layer(header(
                "content-security-policy",
                "frame-ancestors 'none'; base-uri 'self'; object-src 'none'",
            ))
            .layer(header("cross-origin-resource-policy", "same-site"))
            .layer(CompressionLayer::new())
            .layer(CatchPanicLayer::new())
            .layer(TimeoutLayer::with_status_code(
                StatusCode::SERVICE_UNAVAILABLE,
                Duration::from_secs(30),
            ))
            .layer(DefaultBodyLimit::max(1024 * 1024)),
    )
}

async fn measured(path: MatchedPath, request: Request, next: Next) -> Response {
    let begin = Instant::now();
    let method = request.method().to_string();
    let response = next.run(request).await;
    let labels = [
        ("method", method),
        ("route", path.as_str().to_owned()),
        ("status", response.status().as_u16().to_string()),
    ];
    metrics::histogram!("http_request_duration_seconds", &labels).record(begin.elapsed());
    response
}

#[tokio::main]
async fn main() {
    let variable = |name| std::env::var(name).unwrap_or_else(|_| panic!("set {name}"));
    let pool = PgPoolOptions::new()
        .max_connections(16)
        .connect(&variable("DATABASE_URL"))
        .await
        .expect("a database");
    let key = DecodingKey::from_secret(variable("JWT_SECRET").as_bytes());
    let router = Router::new()
        .route("/json/{name}", get(json))
        .route("/products/{id}", get(read))
        .route("/products/{id}/stock", put(write))
        .route("/page", get(page))
        .route("/me", get(me))
        .with_state(App { pool, key });
    let router = if std::env::var_os("PROTECTED").is_some() {
        tracing_subscriber::fmt()
            .json()
            .with_env_filter("info")
            .init();
        metrics_exporter_prometheus::PrometheusBuilder::new()
            .install_recorder()
            .expect("a recorder");
        protected(router)
    } else {
        router
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:8080")
        .await
        .expect("a free port");
    axum::serve(listener, router).await.expect("a server");
}

// The same one as in the application with Scafra.
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;
