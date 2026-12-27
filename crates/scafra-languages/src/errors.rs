//! Errors in the language of the reader.

use scafra::foundation::{http_error::HttpError, FieldError, FieldErrors, ProblemDetails};

use crate::Words;

const NO_VALUES: [(&str, &str); 0] = [];

/// `order_closed` is `order-closed` in a file, because Fluent people write it so.
fn id(kind: &str, code: &str) -> String {
    format!("{kind}-{}", code.replace(['_', '.'], "-"))
}

/// What the framework says when the application said nothing.
fn is_ours(problem: &ProblemDetails) -> bool {
    [
        HttpError::NotFound,
        HttpError::Validation,
        HttpError::InvalidJson,
        HttpError::InvalidJsonData,
        HttpError::UnsupportedMediaType,
        HttpError::PayloadTooLarge,
        HttpError::Unauthorized,
        HttpError::Forbidden,
        HttpError::Internal,
        HttpError::RequestTimeout,
    ]
    .iter()
    .any(|error| problem.title.is_none() && error.problem().detail == problem.detail)
}

/// Writes the title, the details and the fields. What has no translation stays.
pub(crate) fn translate(problem: &mut ProblemDetails, words: &Words) {
    let name = id("error", &problem.code);
    let is_ours = is_ours(problem);
    if let Some(title) = words.find(&name, NO_VALUES) {
        if is_ours {
            problem.detail = Some(title.clone());
        }
        problem.title = Some(title);
    }
    if let Some(detail) = words.find(&format!("{name}.detail"), NO_VALUES) {
        problem.detail = Some(detail);
    }
    for error in &mut problem.errors {
        translate_field(error, words);
    }
}

pub(crate) fn translate_fields(errors: &mut FieldErrors, words: &Words) {
    for error in &mut errors.0 {
        translate_field(error, words);
    }
}

fn translate_field(error: &mut FieldError, words: &Words) {
    let limit = |name: &str| {
        let mut limits = error.limits.iter();
        limits
            .find(|(limit, _)| *limit == name)
            .map(|(_, value)| value.as_str())
    };
    let kind = match (error.code.as_str(), limit("min"), limit("max")) {
        ("length", Some(least), Some(most)) if least == most => "-exact",
        ("length", Some("1"), None) => "-empty",
        ("length" | "range", Some(_), None) => "-min",
        ("length" | "range", None, Some(_)) => "-max",
        _ => "",
    };
    let values = error.limits.iter().map(|(name, value)| {
        // A number is written as the language does: 1.000,5 or 1,000.5.
        let number = value.parse::<f64>().ok().filter(|_| value.len() < 15);
        (
            *name,
            number.map_or_else(|| crate::Value::from(value.as_str()), Into::into),
        )
    });
    if let Some(message) = words.find(&(id("field", &error.code) + kind), values) {
        error.message = message;
    }
}
