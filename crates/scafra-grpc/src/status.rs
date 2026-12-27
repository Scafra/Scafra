//! Errors on their way in and out.

use scafra::{foundation::ProblemDetails, prelude::*};
use tonic::{Code, Status};

/// Turns the errors of an application into those of gRPC.
pub trait OrStatus<T> {
    /// What the client may know is in the status. The rest is in the log, as
    /// for other routes.
    fn or_status(self) -> Result<T, Status>;
}

impl<T, E: Into<AppError>> OrStatus<T> for Result<T, E> {
    fn or_status(self) -> Result<T, Status> {
        self.map_err(|error| status(error.into()))
    }
}

fn status(error: AppError) -> Status {
    let response = error.into_response();
    let problem = response.extensions().get::<ProblemDetails>();
    let detail = problem
        .and_then(|problem| problem.detail.clone())
        .unwrap_or_else(|| "the call failed".to_owned());
    let name = problem.map_or("", |problem| &problem.code);
    let code = scafra::web::grpc::code(response.status().as_u16(), name);
    let code = Code::from_i32(code.into());
    Status::new(code, detail)
}

/// The answer to a request of ours when the other service said no. A missing
/// thing is missing here too; everything else is not the fault of the client.
pub fn to_error(status: Status) -> AppError {
    let problem = |code: u16, name: &str, detail: &str| {
        AppError::Problem(Problem::new(code, name.to_owned()).detail(detail.to_owned()))
    };
    match status.code() {
        Code::NotFound => AppError::NotFound,
        Code::Unavailable | Code::ResourceExhausted => {
            tracing::warn!(%status, "a gRPC service is not available");
            problem(503, "service_unavailable", "a service is not available")
        }
        Code::DeadlineExceeded => {
            tracing::warn!(%status, "a gRPC service was too slow");
            problem(504, "service_timeout", "a service did not answer in time")
        }
        _ => AppError::internal(status),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_client_does_not_read_what_went_wrong_inside() {
        let error = std::io::Error::other("password=secret");
        let status = Err::<(), _>(AppError::internal(error)).or_status();
        let status = status.expect_err("an error");
        assert_eq!(status.code(), Code::Internal);
        assert!(!status.message().contains("secret"));
        let status = Err::<(), _>(AppError::NotFound).or_status();
        assert_eq!(status.expect_err("an error").code(), Code::NotFound);
    }
}
