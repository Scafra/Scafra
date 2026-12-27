//! The schemas that models can follow.

use scafra::web::openapi::schemars::{generate::SchemaSettings, JsonSchema};
use serde_json::{json, Map, Value};

/// What the providers read. Everything else is checked here, when the answer
/// has come.
const KNOWN: [&str; 12] = [
    "$ref",
    "$defs",
    "type",
    "description",
    "properties",
    "required",
    "additionalProperties",
    "items",
    "enum",
    "const",
    "anyOf",
    "format",
];
const FORMATS: [&str; 9] = [
    "date-time",
    "time",
    "date",
    "duration",
    "email",
    "hostname",
    "ipv4",
    "ipv6",
    "uuid",
];

/// The schema of a type, in the part of JSON Schema that every provider has.
pub(crate) fn of<T: JsonSchema>() -> Result<Value, String> {
    let mut settings = SchemaSettings::draft2020_12();
    settings.meta_schema = None;
    let generator = settings.into_generator();
    let mut schema = generator.into_root_schema_for::<T>().to_value();
    if schema["type"] != "object" {
        return Err("the answer must be a struct with named fields".to_owned());
    }
    fit(&mut schema, "the answer")?;
    Ok(schema)
}

fn fit(schema: &mut Value, place: &str) -> Result<(), String> {
    let Value::Object(schema) = schema else {
        // `true` allows anything, and a model would have nothing to follow.
        return Err(format!("{place} can be anything; give it a type"));
    };
    for name in ["oneOf", "allOf"] {
        if let Some(parts) = schema.remove(name) {
            schema.entry("anyOf").or_insert(parts);
        }
    }
    let limits = limits(schema);
    schema.retain(|name, _| KNOWN.contains(&name.as_str()));
    if !limits.is_empty() {
        let text = schema.get("description").and_then(Value::as_str);
        let text = text.map_or_else(|| limits.clone(), |text| format!("{text} ({limits})"));
        schema.insert("description".to_owned(), text.into());
    }
    let is_known = |format: &Value| format.as_str().is_some_and(|name| FORMATS.contains(&name));
    if schema.get("format").is_some_and(|format| !is_known(format)) {
        schema.remove("format");
    }
    if let Some(Value::Object(types)) = schema.get_mut("$defs") {
        for (name, definition) in types {
            fit(definition, &format!("`{name}`"))?;
        }
    }
    if let Some(items) = schema.get_mut("items") {
        fit(items, &format!("an item of {place}"))?;
    }
    if let Some(Value::Array(choices)) = schema.get_mut("anyOf") {
        for choice in choices {
            fit(choice, place)?;
        }
    }
    let is_object = schema.get("type").is_some_and(|kind| {
        kind == "object"
            || kind
                .as_array()
                .is_some_and(|all| all.contains(&json!("object")))
    });
    if is_object {
        if schema
            .get("additionalProperties")
            .is_some_and(|more| *more != false)
        {
            return Err(format!(
                "{place} is a map, which models cannot follow; use a list of names and values"
            ));
        }
        let mut names = Vec::new();
        if let Some(Value::Object(properties)) = schema.get_mut("properties") {
            for (name, property) in properties {
                fit(property, &format!("`{name}`"))?;
                names.push(json!(name));
            }
        }
        // A field that can be missing can also be `null`.
        schema.insert("required".to_owned(), names.into());
        schema.insert("additionalProperties".to_owned(), false.into());
    }
    Ok(())
}

/// The rules that a provider does not read, for the model to read as text.
fn limits(schema: &Map<String, Value>) -> String {
    let words = [
        ("minimum", "at least"),
        ("maximum", "at most"),
        ("exclusiveMinimum", "more than"),
        ("exclusiveMaximum", "less than"),
        ("minLength", "characters, at least"),
        ("maxLength", "characters, at most"),
        ("minItems", "items, at least"),
        ("maxItems", "items, at most"),
        ("pattern", "matches"),
    ];
    let said = words.iter().filter_map(|(name, words)| {
        let value = schema.get(*name)?;
        // Every number without a sign has it.
        let is_plain = *name == "minimum" && value.as_f64() == Some(0.0);
        let text = value
            .as_str()
            .map_or_else(|| value.to_string(), str::to_owned);
        (!is_plain).then(|| format!("{words} {text}"))
    });
    said.collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde::Deserialize;

    use super::*;
    use scafra::prelude::*;

    #[derive(Deserialize, Schema)]
    #[allow(dead_code)]
    struct Order {
        /// The number on the receipt.
        #[schemars(range(min = 1, max = 99))]
        number: u32,
        note: Option<String>,
        lines: Vec<Line>,
    }
    #[derive(Deserialize, Schema)]
    #[allow(dead_code)]
    struct Line {
        kind: Kind,
    }
    #[derive(Deserialize, Schema)]
    #[serde(rename_all = "snake_case")]
    #[allow(dead_code)]
    enum Kind {
        /// It can be sent.
        Goods,
        /// It cannot.
        Service,
    }
    #[derive(Deserialize, Schema)]
    #[allow(dead_code)]
    struct Prices {
        all: BTreeMap<String, u32>,
    }

    #[test]
    fn a_schema_says_only_what_every_provider_reads() {
        let schema = of::<Order>().expect("a schema");
        assert_eq!(schema["additionalProperties"], false);
        assert_eq!(schema["required"], json!(["lines", "note", "number"]));
        let number = &schema["properties"]["number"];
        assert_eq!(number["type"], "integer");
        assert_eq!(
            number["description"],
            "The number on the receipt. (at least 1, at most 99)"
        );
        assert!(number.get("minimum").is_none() && number.get("format").is_none());
        assert_eq!(
            schema["properties"]["note"]["type"],
            json!(["string", "null"])
        );
        assert_eq!(schema["$defs"]["Line"]["additionalProperties"], false);
        assert!(schema["$defs"]["Kind"]["anyOf"].is_array(), "{schema}");
    }

    #[test]
    fn what_a_model_cannot_follow_is_refused_with_its_place() {
        let problem = of::<Prices>().expect_err("a map");
        assert!(problem.starts_with("`all` is a map"), "{problem}");
        assert!(of::<Vec<Line>>().is_err());
    }
}
