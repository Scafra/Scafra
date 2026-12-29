//! Return types that are answers still build and answer, now that the
//! generated handler requires `IntoResponse` at the return type.

use axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
    response::{Html, IntoResponse, Redirect, Response},
};
use scafra::prelude::*;
use serde::Serialize;
use tower::util::ServiceExt;

#[derive(Serialize)]
struct Order {
    id: u64,
}

struct Custom;

impl IntoResponse for Custom {
    fn into_response(self) -> Response {
        (StatusCode::ACCEPTED, "custom").into_response()
    }
}

#[controller("/answers")]
struct Answers;

#[routes(default)]
impl Answers {
    #[get("/text")]
    async fn text(&self) -> &'static str {
        "text"
    }

    #[get("/string")]
    async fn string(&self) -> String {
        "string".to_owned()
    }

    #[get("/nothing")]
    async fn nothing(&self) {}

    #[get("/json")]
    async fn json(&self) -> Json<Order> {
        Json(Order { id: 1 })
    }

    #[get("/result")]
    async fn result(&self) -> Result<Json<Order>, Problem> {
        Ok(Json(Order { id: 2 }))
    }

    #[get("/opaque")]
    async fn opaque(&self) -> impl IntoResponse {
        (StatusCode::CREATED, Json(Order { id: 3 }))
    }

    #[get("/custom")]
    async fn custom(&self) -> Custom {
        Custom
    }

    #[get("/html")]
    async fn html(&self) -> Html<&'static str> {
        Html("<p>html</p>")
    }

    #[get("/redirect")]
    async fn redirect(&self) -> Redirect {
        Redirect::to("/answers/text")
    }

    #[get("/response")]
    async fn response(&self) -> Response {
        StatusCode::NO_CONTENT.into_response()
    }

    #[get("/{id}/{*rest}")]
    async fn wildcard(&self, Path((id, rest)): Path<(u64, String)>) -> String {
        format!("{id} {rest}")
    }
}

#[get("/function/{id}")]
async fn function(Path((id,)): Path<(u64,)>) -> impl IntoResponse {
    Json(Order { id })
}

async fn answer(uri: &str) -> (StatusCode, String) {
    let router = build_router().expect("routes should build");
    let router = __scafra_route_function(router, ());
    let response = router
        .oneshot(Request::get(uri).body(Body::empty()).expect("request"))
        .await
        .expect("router should answer");
    let status = response.status();
    let body = to_bytes(response.into_body(), 1024)
        .await
        .expect("body should be readable");
    (status, String::from_utf8_lossy(&body).into_owned())
}

#[tokio::test]
async fn return_types_that_are_answers_still_answer() {
    for (uri, status, body) in [
        ("/answers/text", StatusCode::OK, "text"),
        ("/answers/string", StatusCode::OK, "string"),
        ("/answers/nothing", StatusCode::OK, ""),
        ("/answers/json", StatusCode::OK, r#"{"id":1}"#),
        ("/answers/result", StatusCode::OK, r#"{"id":2}"#),
        ("/answers/opaque", StatusCode::CREATED, r#"{"id":3}"#),
        ("/answers/custom", StatusCode::ACCEPTED, "custom"),
        ("/answers/html", StatusCode::OK, "<p>html</p>"),
        ("/answers/redirect", StatusCode::SEE_OTHER, ""),
        ("/answers/response", StatusCode::NO_CONTENT, ""),
        ("/answers/7/a/b", StatusCode::OK, "7 a/b"),
        ("/function/8", StatusCode::OK, r#"{"id":8}"#),
    ] {
        assert_eq!(answer(uri).await, (status, body.to_owned()), "{uri}");
    }
}
