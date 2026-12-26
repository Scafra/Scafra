use askama::Template;
use axum::{
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use scafra::{web::written, AppError};

/// A template as the answer to a request.
#[derive(Debug, Clone)]
pub struct View<T>(pub T);

impl<T: Template> View<T> {
    /// For a form with mistakes: status 422, which keeps the page out of every
    /// cache.
    pub fn invalid(self) -> Response {
        self.with_status(StatusCode::UNPROCESSABLE_ENTITY)
    }

    /// The page with another status than 200.
    pub fn with_status(self, status: StatusCode) -> Response {
        let mut response = self.into_response();
        if response.status() == StatusCode::OK {
            *response.status_mut() = status;
        }
        response
    }
}

impl<T: Template> IntoResponse for View<T> {
    fn into_response(self) -> Response {
        match self.0.render() {
            Ok(page) => {
                let mut response = written(StatusCode::OK, "text/html; charset=utf-8", page);
                // The same address can answer HTMX with a part of the page.
                let vary = HeaderValue::from_static("HX-Request");
                response.headers_mut().insert(header::VARY, vary);
                response
            }
            Err(error) => AppError::internal(error).into_response(),
        }
    }
}
