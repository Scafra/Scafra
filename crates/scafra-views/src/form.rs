use std::fmt::Write as _;

use askama::filters::Safe;
use axum::{
    body::Bytes,
    extract::{FromRequest, Request},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
};
use scafra::{FieldErrors, Validate};
use serde::de::DeserializeOwned;

use crate::values::{read, Fields};

/// What a person sent with a form, also when it has mistakes.
///
/// It reads `application/x-www-form-urlencoded`. An empty form for the first
/// view of the page is [`Submitted::empty`], or [`Submitted::with`] for one that
/// changes something that exists.
pub struct Submitted<T> {
    fields: Fields,
    errors: FieldErrors,
    value: Option<T>,
}

impl<T> std::fmt::Debug for Submitted<T> {
    /// Without the values, which can be passwords.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names = self.fields.iter().map(|(name, _)| name).collect::<Vec<_>>();
        formatter
            .debug_struct("Submitted")
            .field("fields", &names)
            .field("errors", &self.errors)
            .finish_non_exhaustive()
    }
}

impl<T> Default for Submitted<T> {
    fn default() -> Self {
        Self::empty()
    }
}

impl<T> Submitted<T> {
    /// A form that nobody has filled in.
    pub fn empty() -> Self {
        Self {
            fields: Vec::new(),
            errors: FieldErrors::new(),
            value: None,
        }
    }

    /// A form that is filled in, as `Submitted::with([("name", &user.name)])`.
    pub fn with<N: Into<String>, V: ToString>(fields: impl IntoIterator<Item = (N, V)>) -> Self {
        let mut form = Self::empty();
        for (name, value) in fields {
            form.put(name.into(), value.to_string());
        }
        form
    }

    fn put(&mut self, name: String, value: String) {
        match self.fields.iter_mut().find(|(other, _)| *other == name) {
            Some((_, values)) => values.push(value),
            None => self.fields.push((name, vec![value])),
        }
    }

    /// The value when there is no mistake, and otherwise the form for the page.
    pub fn accept(mut self) -> Result<T, Self> {
        match self.value.take() {
            Some(value) if self.errors.is_empty() => Ok(value),
            _ => Err(self),
        }
    }

    /// The value, when every field could be read and passed its rules.
    pub fn value(&self) -> Option<&T> {
        self.value.as_ref()
    }

    /// Adds a mistake that only the application can find, such as a name that
    /// somebody else has. An empty field name is for the form as a whole.
    pub fn reject(mut self, field: &str, message: &str) -> Self {
        self.errors.add(field, "rejected", message);
        self
    }

    /// What was written. Never use it for a password.
    pub fn text(&self, field: &str) -> &str {
        self.fields
            .iter()
            .find(|(name, _)| name == field)
            .and_then(|(_, values)| values.last())
            .map_or("", String::as_str)
    }

    /// Whether a value was chosen, for check boxes and lists.
    pub fn has(&self, field: &str, value: &str) -> bool {
        self.fields
            .iter()
            .any(|(name, values)| name == field && values.iter().any(|other| other == value))
    }

    /// The first mistake in a field.
    pub fn error(&self, field: &str) -> Option<&str> {
        self.errors
            .0
            .iter()
            .find(|error| error.field == field)
            .map(|error| error.message.as_str())
    }

    /// Every invalid field.
    pub fn errors(&self) -> &FieldErrors {
        &self.errors
    }

    /// Changes the words of the mistakes, for example into another language.
    /// The function gets the field, the code and the text.
    pub fn explain(mut self, words: impl Fn(&str, &str, &str) -> Option<String>) -> Self {
        for error in &mut self.errors.0 {
            if let Some(message) = words(&error.field, &error.code, &error.message) {
                error.message = message;
            }
        }
        self
    }

    /// `name`, `value` and what a screen reader needs, for `<input>`.
    pub fn field(&self, name: &str) -> Safe<String> {
        let mut attributes = self.blank_field(name).0;
        let value = escaped(self.text(name));
        let _ = write!(attributes, " value=\"{value}\"");
        Safe(attributes)
    }

    /// Like [`field`](Self::field) without the value, for passwords,
    /// `<select>` and `<textarea>`.
    pub fn blank_field(&self, name: &str) -> Safe<String> {
        let name = escaped(name);
        let mut attributes = format!("name=\"{name}\"");
        if self.error(&name).is_some() {
            let _ = write!(
                attributes,
                " aria-invalid=\"true\" aria-describedby=\"{name}-error\""
            );
        }
        Safe(attributes)
    }

    /// `name`, `value`, and `checked` when it was chosen, for check boxes and
    /// radio buttons.
    pub fn choice(&self, name: &str, value: &str) -> Safe<String> {
        let checked = if self.has(name, value) {
            " checked"
        } else {
            ""
        };
        let (name, value) = (escaped(name), escaped(value));
        Safe(format!("name=\"{name}\" value=\"{value}\"{checked}"))
    }

    /// `value`, and `selected` when it was chosen, for `<option>`.
    pub fn option(&self, name: &str, value: &str) -> Safe<String> {
        let selected = if self.has(name, value) {
            " selected"
        } else {
            ""
        };
        Safe(format!("value=\"{}\"{selected}", escaped(value)))
    }

    /// The explanation below a field, or nothing.
    pub fn error_text(&self, field: &str) -> Safe<String> {
        Safe(self.error(field).map_or_else(String::new, |message| {
            format!(
                "<p class=\"field-error\" id=\"{}-error\">{}</p>",
                escaped(field),
                escaped(message)
            )
        }))
    }
}

fn escaped(text: &str) -> String {
    let mut safe = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => safe.push_str("&amp;"),
            '<' => safe.push_str("&lt;"),
            '>' => safe.push_str("&gt;"),
            '"' => safe.push_str("&#34;"),
            '\'' => safe.push_str("&#39;"),
            other => safe.push(other),
        }
    }
    safe
}

impl<T: DeserializeOwned + Validate> Submitted<T> {
    fn parse(body: &[u8]) -> Self {
        let mut form = Self::empty();
        for (name, value) in form_urlencoded::parse(body) {
            form.put(name.into_owned(), value.into_owned());
        }
        match read::<T>(&form.fields) {
            Ok(value) => match value.validate() {
                Ok(()) => form.value = Some(value),
                Err(errors) => form.errors = errors,
            },
            Err(errors) => form.errors = errors,
        }
        form
    }
}

impl<T, S> FromRequest<S> for Submitted<T>
where
    T: DeserializeOwned + Validate + Send,
    S: Send + Sync,
{
    type Rejection = Response;

    async fn from_request(request: Request, state: &S) -> Result<Self, Response> {
        let is_form = request
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|kind| kind.to_str().ok())
            .and_then(|kind| kind.split(';').next())
            .is_some_and(|kind| {
                kind.trim()
                    .eq_ignore_ascii_case("application/x-www-form-urlencoded")
            });
        if !is_form {
            return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE.into_response());
        }
        // The limit for the size of a request applies here too.
        let body = Bytes::from_request(request, state)
            .await
            .map_err(IntoResponse::into_response)?;
        let mut form = Self::parse(&body);
        let translate = scafra::foundation::current::application()
            .and_then(|application| application.get::<scafra::foundation::problem::Translate>());
        if let Some(translate) = translate {
            (translate.0)(&mut form.errors);
        }
        Ok(form)
    }
}

#[cfg(test)]
mod tests {
    use scafra::{FieldErrors, Validate};
    use serde::Deserialize;

    use super::Submitted;

    #[derive(Debug, Deserialize, PartialEq)]
    #[serde(rename_all = "lowercase")]
    enum Size {
        Small,
        Large,
    }

    #[derive(Debug, Deserialize, PartialEq)]
    struct CustomerId(u64);

    #[derive(Debug, Deserialize, PartialEq)]
    #[serde(rename_all = "camelCase")]
    struct Order {
        customer_id: CustomerId,
        amount: i32,
        size: Size,
        note: Option<String>,
        gift: bool,
        tags: Vec<String>,
        #[serde(default = "one")]
        copies: u8,
    }

    fn one() -> u8 {
        1
    }

    impl Validate for Order {
        fn validate_into(&self, _: &str, errors: &mut FieldErrors) {
            if self.amount < 1 {
                errors.add("amount", "range", "must be at least 1");
            }
        }
    }

    fn form(text: &str) -> Submitted<Order> {
        Submitted::parse(text.as_bytes())
    }

    #[test]
    fn a_form_becomes_a_value() {
        let order = form("customerId=7&amount=+3&size=large&note=&gift=on&tags=a&tags=b&other=x")
            .accept()
            .unwrap();
        assert_eq!(
            order,
            Order {
                customer_id: CustomerId(7),
                amount: 3,
                size: Size::Large,
                note: None,
                gift: true,
                tags: vec!["a".to_owned(), "b".to_owned()],
                copies: 1,
            }
        );
        // An empty check box and an empty list are not sent at all.
        let order = form("customerId=7&amount=3&size=small&note=now")
            .accept()
            .unwrap();
        assert_eq!((order.gift, order.tags.len()), (false, 0));
        assert_eq!(order.note.as_deref(), Some("now"));
    }

    #[test]
    fn every_mistake_is_found_and_what_was_written_stays() {
        let form = form("customerId=x&amount=many&size=huge&note=a%22b")
            .accept()
            .unwrap_err();
        assert_eq!(
            form.error("customerId"),
            Some("must be a whole number that is not negative")
        );
        assert_eq!(form.error("amount"), Some("must be a whole number"));
        assert_eq!(form.error("size"), Some("is not valid"));
        assert_eq!(form.text("amount"), "many");
        assert_eq!(form.field("note").0, "name=\"note\" value=\"a&#34;b\"");
        assert!(form
            .field("amount")
            .0
            .contains("aria-describedby=\"amount-error\""));
        assert_eq!(
            form.error_text("amount").0,
            "<p class=\"field-error\" id=\"amount-error\">must be a whole number</p>"
        );
        assert_eq!(form.error_text("note").0, "");
    }

    #[test]
    fn missing_fields_and_rules_are_explained() {
        let empty = form("").accept().unwrap_err();
        assert_eq!(empty.error("customerId"), Some("is required"));
        assert_eq!(empty.error("amount"), Some("is required"));
        let rule = form("customerId=7&amount=0&size=small")
            .accept()
            .unwrap_err();
        assert_eq!(rule.error("amount"), Some("must be at least 1"));
        assert!(rule.option("size", "small").0.ends_with("selected"));
        let other = rule.explain(|_, code, _| (code == "range").then(|| "mindst 1".to_owned()));
        assert_eq!(other.error("amount"), Some("mindst 1"));
        let taken = form("customerId=7&amount=1&size=small").reject("", "sold out");
        assert_eq!(taken.accept().unwrap_err().error(""), Some("sold out"));
    }

    #[test]
    fn passwords_are_not_part_of_the_debug_output() {
        let text = format!("{:?}", form("amount=secret"));
        assert!(!text.contains("secret"), "{text}");
    }
}
