//! From the type of an entity to a form, and back.

use scafra::{
    data::{EntityField, FieldRole},
    FieldErrors,
};
use serde_json::{json, Map, Value};

use crate::resource::words;

/// A field as the pages see it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Field {
    pub(crate) name: String,
    pub(crate) title: String,
    pub(crate) help: String,
    pub(crate) role: FieldRole,
    pub(crate) parent: Option<&'static str>,
    pub(crate) kind: Kind,
    /// It can be `null`.
    pub(crate) optional: bool,
    /// For a new row, when the person does not choose the value.
    pub(crate) empty: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Kind {
    Text {
        /// Such as `2026-12-24`, for a value that is written in one way.
        example: &'static str,
        longest: Option<u64>,
    },
    Integer,
    Number,
    Switch,
    Choice(Vec<String>),
    /// A list or an object, written as JSON.
    Json,
}

impl Field {
    /// Every field of the entity. `schema` is the schema of its JSON.
    pub(crate) fn all(fields: &[EntityField], schema: &Value) -> Vec<Self> {
        let field = |field: &EntityField| Self::new(field, schema);
        fields.iter().map(field).collect()
    }

    fn new(field: &EntityField, root: &Value) -> Self {
        let property = &root["properties"][field.name];
        let (kind, optional) = Kind::of(property, root);
        let empty = if optional {
            Value::Null
        } else {
            kind.empty(field.role)
        };
        let mut help = property["description"].as_str().unwrap_or_default();
        // The first paragraph is enough beside a form.
        help = help.split("\n\n").next().unwrap_or_default();
        Self {
            name: field.name.to_owned(),
            title: words(field.name),
            help: help.to_owned(),
            role: field.role,
            parent: field.parent,
            kind,
            optional,
            empty,
        }
    }

    /// Whether the person writes it: in a new row, or in one that exists.
    pub(crate) fn is_written(&self, is_new: bool) -> bool {
        match self.role {
            FieldRole::Value => true,
            FieldRole::AssignedId => is_new,
            _ => false,
        }
    }

    /// Reads what the form has. A check box that is not marked sends nothing.
    fn read(&self, text: Option<&str>) -> Result<Value, &'static str> {
        let text = text.unwrap_or_default();
        if self.kind == Kind::Switch && !self.optional {
            return Ok(Value::Bool(text == "true"));
        }
        if self.optional && text.is_empty() {
            return Ok(Value::Null);
        }
        match &self.kind {
            Kind::Text { .. } => Ok(Value::String(text.replace("\r\n", "\n"))),
            Kind::Integer => {
                let text = text.trim();
                let signed = text.parse::<i64>().map(Value::from);
                signed
                    .or_else(|_| text.parse::<u64>().map(Value::from))
                    .map_err(|_| "must be a whole number")
            }
            Kind::Number => match text.trim().parse::<f64>() {
                Ok(number) if number.is_finite() => Ok(json!(number)),
                _ => Err("must be a number"),
            },
            Kind::Switch => match text {
                "true" => Ok(Value::Bool(true)),
                "false" => Ok(Value::Bool(false)),
                _ => Err("must be yes or no"),
            },
            Kind::Choice(choices) => {
                if choices.iter().any(|choice| choice == text) {
                    Ok(Value::String(text.to_owned()))
                } else {
                    Err("is not one of the choices")
                }
            }
            Kind::Json => serde_json::from_str(text).map_err(|_| "must be valid JSON"),
        }
    }
}

impl Kind {
    /// The kind of a property, and whether it can be `null`.
    fn of(property: &Value, root: &Value) -> (Self, bool) {
        // A type with a name is described once, in `$defs`.
        if let Some(reference) = property["$ref"].as_str() {
            let target = reference.strip_prefix('#').unwrap_or_default();
            return match root.pointer(target) {
                // A type that has itself inside is written as JSON.
                Some(target) if target["$ref"].is_null() => Self::of(target, root),
                _ => (Self::Json, false),
            };
        }
        for union in ["anyOf", "oneOf"] {
            let Some(parts) = property[union].as_array() else {
                continue;
            };
            if let Some(choices) = choices(parts) {
                return (Self::Choice(choices), false);
            }
            let is_null = |part: &&Value| part["type"] == "null";
            let others = parts
                .iter()
                .filter(|part| !is_null(part))
                .collect::<Vec<_>>();
            if let ([other], true) = (others.as_slice(), others.len() < parts.len()) {
                return (Self::of(other, root).0, true);
            }
            return (Self::Json, others.len() < parts.len());
        }
        let types = match &property["type"] {
            Value::Array(types) => types.iter().filter_map(Value::as_str).collect(),
            Value::String(name) => vec![name.as_str()],
            _ => Vec::new(),
        };
        let optional = types.contains(&"null");
        if let Some(values) = property["enum"].as_array() {
            let texts = values.iter().filter_map(Value::as_str);
            let texts = texts.map(str::to_owned).collect::<Vec<_>>();
            let others = values.iter().filter(|value| !value.is_null()).count();
            if texts.len() == others {
                let has_null = others < values.len();
                return (Self::Choice(texts), optional || has_null);
            }
        }
        let has = |name: &str| types.contains(&name);
        let kind = if has("array") || has("object") {
            Self::Json
        } else if has("string") {
            // A decimal number is `string` or `number`, and a text keeps every
            // digit.
            Self::Text {
                example: match property["format"].as_str() {
                    Some("date-time") => "2026-12-24T18:00:00Z",
                    Some("date") => "2026-12-24",
                    Some("partial-date-time") => "2026-12-24T18:00:00",
                    Some("partial-time" | "time") => "18:00:00",
                    Some("uuid") => "6f1c2f0e-0c52-4f0e-9a53-3f6a4b1e7f10",
                    Some("email") => "ada@example.com",
                    _ => "",
                },
                longest: property["maxLength"].as_u64(),
            }
        } else if has("boolean") {
            Self::Switch
        } else if has("integer") {
            Self::Integer
        } else if has("number") {
            Self::Number
        } else {
            Self::Json
        };
        (kind, optional)
    }

    /// A value that the entity can be read from. The database, or the work that
    /// saves the row, puts the right one there.
    fn empty(&self, role: FieldRole) -> Value {
        match self {
            Self::Text { example, .. } => match (role, *example) {
                (FieldRole::Tenant, _) | (_, "") => json!(""),
                (_, example) if example.len() == 36 => {
                    json!("00000000-0000-0000-0000-000000000000")
                }
                (_, example) => json!(example),
            },
            Self::Integer if role == FieldRole::Version => json!(1),
            Self::Integer => json!(0),
            Self::Number => json!(0.0),
            Self::Switch => json!(false),
            Self::Choice(choices) => json!(choices.first()),
            Self::Json => Value::Null,
        }
    }
}

/// The names of an enum, when each part of the union is one.
fn choices(parts: &[Value]) -> Option<Vec<String>> {
    let mut choices = Vec::new();
    for part in parts {
        if let Some(name) = part["const"].as_str() {
            choices.push(name.to_owned());
        } else {
            let names = part["enum"].as_array()?;
            for name in names {
                choices.push(name.as_str()?.to_owned());
            }
        }
    }
    Some(choices)
}

/// What the person wrote, for the fields that `shown` lets through. A field
/// that was not in the form is not in the answer.
pub(crate) fn read<'a>(
    fields: impl Iterator<Item = &'a Field>,
    form: &[(String, String)],
) -> Result<Map<String, Value>, FieldErrors> {
    let mut values = Map::new();
    let mut errors = FieldErrors::new();
    for field in fields {
        let mut given = form.iter().filter(|(name, _)| *name == input(&field.name));
        match field.read(given.next().map(|(_, value)| value.as_str())) {
            Ok(value) => {
                values.insert(field.name.clone(), value);
            }
            Err(message) => errors.add(&*field.name, "invalid", message),
        }
    }
    if errors.is_empty() {
        Ok(values)
    } else {
        Err(errors)
    }
}

/// The name of the input, apart from those that the pages use themselves.
pub(crate) fn input(field: &str) -> String {
    format!("field.{field}")
}

/// How a value looks in a list or a form.
pub(crate) fn text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        Value::Array(_) | Value::Object(_) => {
            serde_json::to_string_pretty(value).unwrap_or_default()
        }
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(schema: Value) -> Field {
        let root = json!({
            "properties": { "it": schema },
            "$defs": {
                "Status": { "enum": ["open", "paid"], "type": "string" },
                "Way": { "oneOf": [
                    { "const": "post", "description": "By post." },
                    { "enum": ["shop", "door"], "type": "string" },
                ]},
            },
        });
        let entity = EntityField {
            name: "it",
            role: FieldRole::Value,
            parent: None,
        };
        Field::new(&entity, &root)
    }

    #[test]
    fn the_schema_decides_the_kind() {
        let kind = |schema| {
            let field = field(schema);
            (field.kind, field.optional)
        };
        let choice =
            |names: &[&str]| Kind::Choice(names.iter().map(|name| (*name).into()).collect());
        assert_eq!(kind(json!({"type": "integer"})), (Kind::Integer, false));
        assert_eq!(
            kind(json!({"type": ["integer", "null"]})),
            (Kind::Integer, true)
        );
        assert_eq!(kind(json!({"type": "boolean"})), (Kind::Switch, false));
        assert_eq!(
            kind(json!({"$ref": "#/$defs/Status"})),
            (choice(&["open", "paid"]), false)
        );
        assert_eq!(
            kind(json!({"anyOf": [{"$ref": "#/$defs/Way"}, {"type": "null"}]})),
            (choice(&["post", "shop", "door"]), true)
        );
        assert_eq!(kind(json!({"type": "array"})), (Kind::Json, false));
        assert_eq!(kind(json!(true)), (Kind::Json, false));
        let decimal = kind(json!({"type": ["string", "number"], "pattern": "x"}));
        assert!(matches!(decimal, (Kind::Text { .. }, false)));
    }

    #[test]
    fn what_was_written_becomes_json() {
        let read = |schema: Value, text: Option<&str>| field(schema).read(text);
        let integer = json!({"type": "integer"});
        assert_eq!(
            read(integer.clone(), Some(" 9007199254740993 ")),
            Ok(json!(9007199254740993_i64))
        );
        assert_eq!(
            read(integer.clone(), Some("18446744073709551615")),
            Ok(json!(u64::MAX))
        );
        assert!(read(integer.clone(), Some("7.5")).is_err());
        assert!(read(integer, Some("")).is_err());
        assert_eq!(
            read(json!({"type": ["string", "null"]}), Some("")),
            Ok(Value::Null)
        );
        assert_eq!(read(json!({"type": "string"}), Some("")), Ok(json!("")));
        assert_eq!(read(json!({"type": "boolean"}), None), Ok(json!(false)));
        assert!(read(json!({"type": "number"}), Some("NaN")).is_err());
        assert!(read(json!({"$ref": "#/$defs/Status"}), Some("gone")).is_err());
        assert_eq!(read(json!({"type": "array"}), Some("[1]")), Ok(json!([1])));
    }

    #[test]
    fn mistakes_are_named_and_unknown_fields_are_left_out() {
        let fields = [field(json!({"type": "integer"}))];
        let form = |value: &str| {
            [("field.it", value), ("field.id", "9")]
                .map(|(name, value)| (name.to_owned(), value.to_owned()))
        };
        let errors = read(fields.iter(), &form("x")).expect_err("not a number");
        assert_eq!(errors.0[0].field, "it");
        let values = read(fields.iter(), &form("3")).expect("a number");
        assert_eq!(Value::Object(values), json!({"it": 3}));
    }
}
