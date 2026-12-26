//! Problem details (RFC 9457) and request validation, independent of HTTP crates.

use serde::Serialize;

/// The public description of a failed request.
///
/// Every field is sent to the client. Internal diagnostics belong in the log,
/// where the same trace id connects the two.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProblemDetails {
    /// The status of the answer.
    pub status: u16,
    /// Stable machine-readable classification, for example `order_closed`.
    pub code: String,
    /// Absolute URI that documents the problem type.
    pub type_uri: Option<String>,
    /// Short text for the problem type. Defaults to the HTTP reason phrase.
    pub title: Option<String>,
    /// What happened, for people.
    pub detail: Option<String>,
    /// Every invalid field.
    pub errors: Vec<FieldError>,
}

impl ProblemDetails {
    /// A problem with a status and a stable code.
    pub fn new(status: u16, code: impl Into<String>) -> Self {
        Self {
            status,
            code: code.into(),
            type_uri: None,
            title: None,
            detail: None,
            errors: Vec::new(),
        }
    }
}

/// One invalid field in a request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FieldError {
    /// Path of the field as the client wrote it, for example `lines[2].quantity`.
    pub field: String,
    /// Stable code: `required`, `length`, `range`, `email`, `pattern` or a custom one.
    pub code: String,
    /// Text for people. Never contains the rejected value.
    pub message: String,
    /// What the rule asked for, such as `min` and `max`. It is in `message`,
    /// and here for one who writes it in another language.
    #[serde(skip)]
    pub limits: Vec<(&'static str, String)>,
}

/// Writes the errors of fields in the language of the running request. An
/// extension gives one to the application, and forms ask for it.
#[doc(hidden)]
#[derive(Clone)]
pub struct Translate(pub std::sync::Arc<dyn Fn(&mut FieldErrors) + Send + Sync>);

/// Every problem found in one value.
#[derive(Debug, Clone, Default, PartialEq, Eq, thiserror::Error)]
#[error("{} field(s) failed validation", .0.len())]
pub struct FieldErrors(pub Vec<FieldError>);

impl FieldErrors {
    /// No errors yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether everything is valid.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Adds an invalid field with a stable code and a text for people.
    pub fn add(
        &mut self,
        field: impl Into<String>,
        code: impl Into<String>,
        message: impl Into<String>,
    ) {
        self.add_with_limits(field, code, message, Vec::new());
    }

    /// As [`FieldErrors::add`], with what the rule asked for.
    pub fn add_with_limits(
        &mut self,
        field: impl Into<String>,
        code: impl Into<String>,
        message: impl Into<String>,
        limits: Vec<(&'static str, String)>,
    ) {
        self.0.push(FieldError {
            field: field.into(),
            code: code.into(),
            message: message.into(),
            limits,
        });
    }
}

/// A value that can check its own rules. Normally derived.
pub trait Validate {
    /// Adds every problem to `errors`. `path` is the location of this value in
    /// the request and is empty for the outermost value.
    fn validate_into(&self, path: &str, errors: &mut FieldErrors);

    /// Reports every rule that is broken.
    fn validate(&self) -> Result<(), FieldErrors> {
        let mut errors = FieldErrors::new();
        self.validate_into("", &mut errors);
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }
}

impl<T: Validate> Validate for Option<T> {
    fn validate_into(&self, path: &str, errors: &mut FieldErrors) {
        if let Some(value) = self {
            value.validate_into(path, errors);
        }
    }
}

impl<T: Validate> Validate for Box<T> {
    fn validate_into(&self, path: &str, errors: &mut FieldErrors) {
        (**self).validate_into(path, errors);
    }
}

impl<T: Validate> Validate for Vec<T> {
    fn validate_into(&self, path: &str, errors: &mut FieldErrors) {
        for (index, value) in self.iter().enumerate() {
            value.validate_into(&format!("{path}[{index}]"), errors);
        }
    }
}

/// Building blocks for the generated validation code.
#[doc(hidden)]
pub mod rules {
    pub fn join(path: &str, field: &str) -> String {
        if path.is_empty() {
            field.to_owned()
        } else {
            format!("{path}.{field}")
        }
    }

    /// Values with a length: characters for text and items for lists.
    pub trait Length {
        fn length(&self) -> Option<usize>;
    }
    impl Length for String {
        fn length(&self) -> Option<usize> {
            Some(self.chars().count())
        }
    }
    impl Length for str {
        fn length(&self) -> Option<usize> {
            Some(self.chars().count())
        }
    }
    impl<T> Length for Vec<T> {
        fn length(&self) -> Option<usize> {
            Some(self.len())
        }
    }
    impl<T: Length> Length for Option<T> {
        fn length(&self) -> Option<usize> {
            self.as_ref().and_then(Length::length)
        }
    }

    /// Text values, also when they are optional.
    pub trait Text {
        fn text(&self) -> Option<&str>;
    }
    impl Text for String {
        fn text(&self) -> Option<&str> {
            Some(self)
        }
    }
    impl<T: Text> Text for Option<T> {
        fn text(&self) -> Option<&str> {
            self.as_ref().and_then(Text::text)
        }
    }

    /// Comparable values, also when they are optional.
    pub trait Bounded<T> {
        fn below(&self, minimum: &T) -> bool;
        fn above(&self, maximum: &T) -> bool;
    }
    impl<T: PartialOrd> Bounded<T> for T {
        fn below(&self, minimum: &T) -> bool {
            // A value that cannot be compared (NaN) is outside every range.
            !matches!(
                self.partial_cmp(minimum),
                Some(std::cmp::Ordering::Greater | std::cmp::Ordering::Equal)
            )
        }
        fn above(&self, maximum: &T) -> bool {
            !matches!(
                self.partial_cmp(maximum),
                Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal)
            )
        }
    }
    impl<T: PartialOrd> Bounded<T> for Option<T> {
        fn below(&self, minimum: &T) -> bool {
            self.as_ref().is_some_and(|value| value.below(minimum))
        }
        fn above(&self, maximum: &T) -> bool {
            self.as_ref().is_some_and(|value| value.above(maximum))
        }
    }

    /// A deliberately simple check: one `@`, a non-empty local part and a
    /// domain with a dot. Only a sent message proves that an address works.
    pub fn is_email(value: &str) -> bool {
        let Some((local, domain)) = value.split_once('@') else {
            return false;
        };
        value.len() <= 254
            && !local.is_empty()
            && !domain.contains('@')
            && !value
                .chars()
                .any(|character| character.is_whitespace() || character.is_control())
            && domain.contains('.')
            && domain
                .split('.')
                .all(|label| !label.is_empty() && !label.starts_with('-') && !label.ends_with('-'))
    }

    pub fn length_message(minimum: Option<usize>, maximum: Option<usize>) -> String {
        match (minimum, maximum) {
            (Some(minimum), Some(maximum)) if minimum == maximum => {
                format!("must have length {minimum}")
            }
            (Some(minimum), Some(maximum)) => {
                format!("must have length {minimum} to {maximum}")
            }
            (Some(1), None) => "must not be empty".to_owned(),
            (Some(minimum), None) => format!("must have length {minimum} or more"),
            (None, Some(maximum)) => format!("must have length {maximum} or less"),
            (None, None) => "has an invalid length".to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{rules::*, *};

    struct Line(u32);
    impl Validate for Line {
        fn validate_into(&self, path: &str, errors: &mut FieldErrors) {
            if self.0.below(&1) {
                errors.add(join(path, "quantity"), "range", "must be at least 1");
            }
        }
    }

    #[test]
    fn nested_lists_report_the_path_of_each_field() {
        let errors = vec![Line(1), Line(0)].validate().unwrap_err();
        assert_eq!(errors.0[0].field, "[1].quantity");
    }

    #[test]
    fn email_rejects_common_mistakes() {
        assert!(is_email("ada@example.com"));
        for invalid in [
            "",
            "ada",
            "@example.com",
            "a@b",
            "a@b..c",
            "a b@c.dk",
            "a@b@c.dk",
        ] {
            assert!(!is_email(invalid), "{invalid}");
        }
    }

    #[test]
    fn values_that_cannot_be_compared_are_outside_the_range() {
        assert!(f64::NAN.below(&0.0) && f64::NAN.above(&1.0));
        assert!(!None::<u8>.below(&1));
    }
}
