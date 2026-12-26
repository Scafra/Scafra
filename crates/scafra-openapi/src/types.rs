use axum::{
    extract::{Json, Path, Query},
    http::StatusCode,
};
use schemars::JsonSchema;

use crate::Operation;

/// An extractor that describes what it reads.
pub trait ApiInput {
    /// Adds the parameters or the body that the type reads.
    fn describe_input(operation: &mut Operation<'_>);
}

/// A return type that describes the successful response.
pub trait ApiOutput {
    /// Adds the answers that the type gives.
    fn describe_output(operation: &mut Operation<'_>);
}

/// An error type that lists its responses. Implemented by `#[derive(Problem)]`.
pub trait ApiProblem {
    /// Status, code and text of each response.
    const PROBLEMS: &'static [(u16, &'static str, &'static str)];
}

impl<T: JsonSchema> ApiInput for Json<T> {
    fn describe_input(operation: &mut Operation<'_>) {
        operation.json_body::<T>();
    }
}

impl<T: JsonSchema> ApiInput for Path<T> {
    fn describe_input(operation: &mut Operation<'_>) {
        operation.path_parameters::<T>();
    }
}

impl<T: JsonSchema> ApiInput for Query<T> {
    fn describe_input(operation: &mut Operation<'_>) {
        operation.query_parameters::<T>();
    }
}

impl<T: JsonSchema> ApiOutput for Json<T> {
    fn describe_output(operation: &mut Operation<'_>) {
        operation.json_response::<T>(200, "OK");
    }
}

impl ApiOutput for String {
    fn describe_output(operation: &mut Operation<'_>) {
        operation.text_response(200);
    }
}

impl ApiOutput for &'static str {
    fn describe_output(operation: &mut Operation<'_>) {
        operation.text_response(200);
    }
}

impl ApiOutput for () {
    fn describe_output(operation: &mut Operation<'_>) {
        operation.empty_response(200, "OK");
    }
}

impl ApiOutput for StatusCode {
    fn describe_output(operation: &mut Operation<'_>) {
        operation.any_success();
    }
}

/// The status is chosen while the handler runs, so only the body is known.
impl<T: ApiOutput> ApiOutput for (StatusCode, T) {
    fn describe_output(operation: &mut Operation<'_>) {
        T::describe_output(operation);
        operation.any_success();
    }
}

impl<T: ApiOutput, E> ApiOutput for Result<T, E> {
    fn describe_output(operation: &mut Operation<'_>) {
        T::describe_output(operation);
    }
}

/// Finds the best description for a type without requiring one.
///
/// Rust prefers a method that needs fewer references. The implementations for
/// described types take one reference and the fallbacks take two, so types
/// without a schema still compile.
#[doc(hidden)]
pub mod probe {
    use std::marker::PhantomData;

    use super::{ApiInput, ApiOutput, ApiProblem};
    use crate::Operation;

    pub struct Probe<T>(PhantomData<fn() -> T>);

    impl<T> Probe<T> {
        #[allow(clippy::new_without_default)]
        pub const fn new() -> Self {
            Self(PhantomData)
        }
    }

    pub trait Input {
        fn input(&self, operation: &mut Operation<'_>);
    }
    impl<T: ApiInput> Input for Probe<T> {
        fn input(&self, operation: &mut Operation<'_>) {
            T::describe_input(operation);
        }
    }
    pub trait UnknownInput {
        fn input(&self, _operation: &mut Operation<'_>) {}
    }
    impl<T> UnknownInput for &Probe<T> {}

    pub trait Output {
        fn output(&self, operation: &mut Operation<'_>);
    }
    impl<T: ApiOutput> Output for Probe<T> {
        fn output(&self, operation: &mut Operation<'_>) {
            T::describe_output(operation);
        }
    }
    pub trait UnknownOutput {
        fn output(&self, _operation: &mut Operation<'_>) {}
    }
    impl<T> UnknownOutput for &Probe<T> {}

    pub trait Problems {
        fn problems(&self, operation: &mut Operation<'_>);
    }
    impl<T, E: ApiProblem> Problems for Probe<Result<T, E>> {
        fn problems(&self, operation: &mut Operation<'_>) {
            for (status, code, text) in E::PROBLEMS {
                operation.problem_response(*status, &format!("`{code}`: {text}"));
            }
        }
    }
    pub trait UnknownProblems {
        fn problems(&self, _operation: &mut Operation<'_>) {}
    }
    impl<T> UnknownProblems for &Probe<T> {}
}
