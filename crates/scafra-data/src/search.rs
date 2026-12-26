use std::{collections::BTreeMap, marker::PhantomData};

use serde::{de::Error as _, Deserialize, Deserializer};

use crate::{Entity, Page};

/// What a client wants to see of a list. A route takes it as an argument.
///
/// ```text
/// GET /orders?status=paid&total.gte=100&sort=-createdAt,id&page=2&size=50
/// ```
///
/// Only fields with `#[search]` can be used. Another name, or a value of the
/// wrong type, is answered with 400.
#[derive(Debug, PartialEq, Eq)]
pub struct Search<E> {
    pub(crate) filters: Vec<Filter>,
    pub(crate) sort: Vec<Order>,
    page: Page,
    entity: PhantomData<fn() -> E>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Filter {
    pub(crate) column: usize,
    pub(crate) operator: Operator,
    pub(crate) value: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Order {
    pub(crate) column: usize,
    pub(crate) descending: bool,
}

/// How a column is compared with a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Operator {
    /// `status=paid`
    Equal,
    /// `status.ne=paid`
    NotEqual,
    /// `total.gt=100`
    Greater,
    /// `total.gte=100`
    GreaterOrEqual,
    /// `total.lt=100`
    Less,
    /// `total.lte=100`
    LessOrEqual,
    /// `name.contains=ada`, for text.
    Contains,
}

impl Operator {
    fn named(name: &str) -> Option<Self> {
        Some(match name {
            "eq" => Self::Equal,
            "ne" => Self::NotEqual,
            "gt" => Self::Greater,
            "gte" => Self::GreaterOrEqual,
            "lt" => Self::Less,
            "lte" => Self::LessOrEqual,
            "contains" => Self::Contains,
            _ => return None,
        })
    }

    pub(crate) fn sql(self) -> &'static str {
        match self {
            Self::Equal => "=",
            Self::NotEqual => "<>",
            Self::Greater => ">",
            Self::GreaterOrEqual => ">=",
            Self::Less => "<",
            Self::LessOrEqual => "<=",
            Self::Contains => "like",
        }
    }
}

/// Why a search was not accepted. Safe to show to the client.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("`{field}` {message}")]
pub struct SearchError {
    field: String,
    message: String,
}

impl SearchError {
    fn new(field: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            field: field.into(),
            message: message.into(),
        }
    }

    /// The name in the address.
    pub fn field(&self) -> &str {
        &self.field
    }
}

impl<E> Clone for Search<E> {
    fn clone(&self) -> Self {
        Self {
            filters: self.filters.clone(),
            sort: self.sort.clone(),
            page: self.page,
            entity: PhantomData,
        }
    }
}

impl<E: Entity> Default for Search<E> {
    fn default() -> Self {
        Self::new()
    }
}

impl<E: Entity> Search<E> {
    /// Finds every row, until something is added.
    pub fn new() -> Self {
        Self {
            filters: Vec::new(),
            sort: Vec::new(),
            page: Page::default(),
            entity: PhantomData,
        }
    }

    /// Adds a condition. All of them must hold.
    pub fn filter(
        mut self,
        name: &str,
        operator: Operator,
        value: impl Into<String>,
    ) -> Result<Self, SearchError> {
        let (column, value) = (Self::column(name)?, value.into());
        if operator != Operator::Contains {
            E::check_search(column, &value)
                .map_err(|_| SearchError::new(name, "has the wrong type"))?;
        }
        self.filters.push(Filter {
            column,
            operator,
            value,
        });
        Ok(self)
    }

    /// Adds names to sort on, for example `-createdAt,id`. A `-` in front gives
    /// the largest first.
    pub fn sorted(mut self, names: &str) -> Result<Self, SearchError> {
        for name in names.split(',').filter(|name| !name.trim().is_empty()) {
            let name = name.trim();
            let (name, descending) = match name.strip_prefix('-') {
                Some(name) => (name, true),
                None => (name, false),
            };
            self.sort.push(Order {
                column: Self::column(name)?,
                descending,
            });
        }
        Ok(self)
    }

    /// Asks for this page.
    pub fn with_page(mut self, page: Page) -> Self {
        self.page = page;
        self
    }

    /// The page that is asked for.
    pub fn page(&self) -> Page {
        self.page
    }

    /// Without filters and order.
    pub fn is_plain(&self) -> bool {
        self.filters.is_empty() && self.sort.is_empty()
    }

    fn column(name: &str) -> Result<usize, SearchError> {
        E::SEARCH
            .iter()
            .position(|column| column.name == name)
            .ok_or_else(|| {
                let names = E::SEARCH
                    .iter()
                    .map(|column| format!("`{}`", column.name))
                    .collect::<Vec<_>>()
                    .join(", ");
                let message = if names.is_empty() {
                    "is unknown; this list cannot be filtered or sorted".to_owned()
                } else {
                    format!("is unknown; use one of {names}")
                };
                SearchError::new(name.chars().take(100).collect::<String>(), message)
            })
    }
}

impl<E: Entity> Search<E> {
    /// Reads the names and values of an address.
    pub fn read<'a>(
        given: impl IntoIterator<Item = (std::borrow::Cow<'a, str>, std::borrow::Cow<'a, str>)>,
    ) -> Result<Self, SearchError> {
        let mut search = Self::new();
        for (key, value) in given {
            let number = || {
                value
                    .parse::<u32>()
                    .map_err(|_| SearchError::new(&*key, "must be a whole number"))
            };
            search = match &*key {
                "page" => {
                    search.page.page = number()?;
                    search
                }
                "size" => {
                    search.page.size = number()?;
                    search
                }
                "sort" => search.sorted(&value)?,
                key => {
                    let (name, operator) = match key.split_once('.') {
                        Some((name, operator)) => (name, Operator::named(operator)),
                        None => (key, Some(Operator::Equal)),
                    };
                    let operator = operator.ok_or_else(|| {
                        SearchError::new(
                            name,
                            "has an unknown comparison; use `eq`, `ne`, `gt`, `gte`, `lt`, `lte` or `contains`",
                        )
                    })?;
                    search.filter(name, operator, value)?
                }
            };
        }
        Ok(search)
    }
}

impl<'de, E: Entity> Deserialize<'de> for Search<E> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let given = BTreeMap::<String, String>::deserialize(deserializer)?;
        Self::read(
            given
                .into_iter()
                .map(|(key, value)| (key.into(), value.into())),
        )
        .map_err(D::Error::custom)
    }
}

/// `400` names the parameter that is wrong.
#[cfg(feature = "web")]
impl<E: Entity, S: Send + Sync> scafra_web::axum::extract::FromRequestParts<S> for Search<E> {
    type Rejection = scafra_web::axum::response::Response;

    async fn from_request_parts(
        parts: &mut scafra_web::axum::http::request::Parts,
        _state: &S,
    ) -> Result<Self, Self::Rejection> {
        let query = parts.uri.query().unwrap_or_default();
        Self::read(form_urlencoded::parse(query.as_bytes())).map_err(|error| {
            let mut errors = scafra_foundation::FieldErrors::new();
            errors.add(error.field, "invalid_parameter", error.message);
            scafra_web::axum::response::IntoResponse::into_response(scafra_web::Problem::from(
                errors,
            ))
        })
    }
}

#[cfg(all(feature = "web", feature = "openapi"))]
impl<E: Entity> scafra_web::openapi::ApiInput for Search<E> {
    fn describe_input(operation: &mut scafra_web::openapi::Operation<'_>) {
        operation.query_parameters::<Self>();
    }
}

/// Reads text from an address as the type of a field.
#[doc(hidden)]
pub fn read_value<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, WrongValue> {
    serde_json::from_value(serde_json::Value::String(text.to_owned()))
        .or_else(|_| serde_json::from_str(text))
        .map_err(|_| WrongValue)
}

/// The text is not a value of the column.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the value has the wrong type")]
pub struct WrongValue;

#[cfg(feature = "openapi")]
impl<E: Entity> schemars::JsonSchema for Search<E> {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Search".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let mut properties = serde_json::Map::new();
        properties.insert(
            "page".to_owned(),
            serde_json::json!({"type": "integer", "minimum": 0, "default": 0, "description": "Starts at 0."}),
        );
        properties.insert(
            "size".to_owned(),
            serde_json::json!({"type": "integer", "minimum": 1, "maximum": Page::MAX_SIZE, "default": 20}),
        );
        let names = E::SEARCH
            .iter()
            .map(|column| column.name)
            .collect::<Vec<_>>();
        if !names.is_empty() {
            properties.insert(
                "sort".to_owned(),
                serde_json::json!({
                    "type": "string",
                    "description": format!("Names with commas between, and `-` in front for the largest first: {}.", names.join(", ")),
                }),
            );
        }
        for name in names {
            properties.insert(
                name.to_owned(),
                serde_json::json!({
                    "type": "string",
                    "description": format!("Also as `{name}.ne`, `.gt`, `.gte`, `.lt`, `.lte` and `.contains`."),
                }),
            );
        }
        let mut schema = schemars::Schema::default();
        schema.insert("type".to_owned(), "object".into());
        schema.insert("properties".to_owned(), properties.into());
        schema
    }
}
