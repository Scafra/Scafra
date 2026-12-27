//! Compares an answer with the description of the API.

use serde_json::Value;

/// References to references, and values in values.
const DEPTH: usize = 64;

/// What an application answered.
#[derive(Debug, Clone, Copy)]
pub struct Answer<'a> {
    /// `GET`, `POST` and so on.
    pub method: &'a str,
    /// The path of the request, without the part after `?`.
    pub path: &'a str,
    /// The status.
    pub status: u16,
    /// The header `Content-Type`.
    pub content_type: Option<&'a str>,
    /// The body.
    pub body: &'a [u8],
}

/// Everything in an answer that is not in the document. The list is empty for
/// a route that the document does not have, such as a page.
pub fn check(document: &Value, answer: Answer<'_>) -> Vec<String> {
    let Some(operation) = operation(document, answer.method, answer.path) else {
        return Vec::new();
    };
    let responses = &operation["responses"];
    let range = format!("{}XX", answer.status / 100);
    let exact = responses.get(answer.status.to_string());
    let response = exact.or_else(|| responses.get(range)).or_else(|| {
        // A failure in general is in the document for each route.
        (answer.status >= 400)
            .then(|| responses.get("default"))
            .flatten()
    });
    let Some(response) = response else {
        // Where a redirect goes, and what a cache has, belongs to HTTP.
        if (300..400).contains(&answer.status) {
            return Vec::new();
        }
        return vec![format!(
            "the status {} is not in the document",
            answer.status
        )];
    };
    let Some(content) = response["content"].as_object() else {
        if answer.body.is_empty() || answer.status >= 400 {
            return Vec::new();
        }
        return vec!["the document says that there is no body".to_owned()];
    };
    if answer.method == "HEAD" || content.contains_key("*/*") {
        return Vec::new();
    }
    let media = answer
        .content_type
        .and_then(|value| value.split(';').next())
        .unwrap_or_default()
        .trim();
    let Some(schema) = content.get(media).map(|content| &content["schema"]) else {
        let known = content.keys().map(String::as_str).collect::<Vec<_>>();
        return vec![format!(
            "the body is `{media}`, and the document has `{}`",
            known.join("`, `")
        )];
    };
    if !(media == "application/json" || media.ends_with("+json")) {
        return Vec::new();
    }
    match serde_json::from_slice(answer.body) {
        Ok(value) => {
            let mut problems = Vec::new();
            validate(document, schema, &value, "body", 0, &mut problems);
            problems
        }
        Err(error) => vec![format!("the body is not JSON: {error}")],
    }
}

/// The path with the most fixed parts, as the router chooses.
fn operation<'a>(document: &'a Value, method: &str, path: &str) -> Option<&'a Value> {
    let wanted = path.split('/').collect::<Vec<_>>();
    let method = method.to_ascii_lowercase();
    document["paths"]
        .as_object()?
        .iter()
        .filter_map(|(template, item)| {
            let parts = template.split('/').collect::<Vec<_>>();
            let fits = parts.len() == wanted.len()
                && parts
                    .iter()
                    .zip(&wanted)
                    .all(|(part, wanted)| part.starts_with('{') || part == wanted);
            let fixed = parts.iter().map(|part| !part.starts_with('{'));
            fits.then(|| (fixed.collect::<Vec<_>>(), item))
        })
        .max_by(|(one, _), (other, _)| one.cmp(other))?
        .1
        .get(method)
}

fn name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(number) if number.is_f64() => "number",
        Value::Number(_) => "integer",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn has_type(value: &Value, wanted: &str) -> bool {
    name(value) == wanted
        || wanted == "number" && value.is_number()
        // 1.0 has no decimals either.
        || wanted == "integer" && value.as_f64().is_some_and(|number| number.fract() == 0.0)
}

fn list(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

/// The words of JSON Schema that types in Rust get. Others are not checked.
fn validate(
    document: &Value,
    schema: &Value,
    value: &Value,
    place: &str,
    depth: usize,
    problems: &mut Vec<String>,
) {
    if depth > DEPTH {
        return;
    }
    let depth = depth + 1;
    if schema == &Value::Bool(false) {
        problems.push(format!("{place} is not allowed"));
        return;
    }
    if let Some(target) = schema["$ref"].as_str() {
        match document.pointer(target.trim_start_matches('#')) {
            Some(schema) => validate(document, schema, value, place, depth, problems),
            None => problems.push(format!("{place}: `{target}` is not in the document")),
        }
    }
    let types = match &schema["type"] {
        Value::String(kind) => vec![kind.as_str()],
        kinds => list(kinds).filter_map(Value::as_str).collect(),
    };
    if !types.is_empty() && !types.iter().any(|kind| has_type(value, kind)) {
        problems.push(format!(
            "{place} is {}, and the document has {}",
            name(value),
            types.join(" or ")
        ));
        return;
    }
    if schema["enum"].is_array() && !list(&schema["enum"]).any(|known| known == value) {
        problems.push(format!(
            "{place} has the value {value}, which is not in the list"
        ));
    }
    if schema.get("const").is_some_and(|known| known != value) {
        problems.push(format!("{place} is {value} and not {}", schema["const"]));
    }
    for part in list(&schema["allOf"]) {
        validate(document, part, value, place, depth, problems);
    }
    for key in ["anyOf", "oneOf"] {
        let mut closest: Option<Vec<String>> = None;
        for part in list(&schema[key]) {
            let mut found = Vec::new();
            validate(document, part, value, place, depth, &mut found);
            // A problem deep in the value is from the part that was meant.
            let deep = |problems: &Vec<String>| {
                problems
                    .iter()
                    .all(|text| !text.starts_with(&format!("{place} ")))
            };
            if closest.as_ref().is_none_or(|known| {
                (found.is_empty(), deep(&found)) > (known.is_empty(), deep(known))
            }) {
                closest = Some(found);
            }
        }
        problems.extend(closest.into_iter().flatten());
    }
    match value {
        Value::Object(fields) => {
            for required in list(&schema["required"]).filter_map(Value::as_str) {
                if !fields.contains_key(required) {
                    problems.push(format!("{place}.{required} is missing"));
                }
            }
            for (name, field) in fields {
                let place = format!("{place}.{name}");
                if let Some(schema) = schema["properties"].get(name) {
                    validate(document, schema, field, &place, depth, problems);
                } else if let Some(schema) = schema.get("additionalProperties") {
                    validate(document, schema, field, &place, depth, problems);
                }
            }
        }
        Value::Array(items) => {
            let first = list(&schema["prefixItems"]).collect::<Vec<_>>();
            for (index, item) in items.iter().enumerate() {
                let schema = first.get(index).copied().or_else(|| schema.get("items"));
                if let Some(schema) = schema {
                    let place = format!("{place}[{index}]");
                    validate(document, schema, item, &place, depth, problems);
                }
            }
            limits(
                schema,
                ["minItems", "maxItems"],
                items.len() as f64,
                place,
                "elements",
                problems,
            );
        }
        Value::String(text) => {
            let length = text.chars().count() as f64;
            limits(
                schema,
                ["minLength", "maxLength"],
                length,
                place,
                "characters",
                problems,
            );
        }
        Value::Number(number) => {
            let number = number.as_f64().unwrap_or_default();
            limits(schema, ["minimum", "maximum"], number, place, "", problems);
        }
        Value::Null | Value::Bool(_) => {}
    }
}

fn limits(
    schema: &Value,
    [least, most]: [&str; 2],
    found: f64,
    place: &str,
    unit: &str,
    problems: &mut Vec<String>,
) {
    let unit = if unit.is_empty() {
        String::new()
    } else {
        format!(" {unit}")
    };
    if let Some(least) = schema[least].as_f64().filter(|least| found < *least) {
        problems.push(format!(
            "{place} has {found}{unit}, and the least is {least}"
        ));
    }
    if let Some(most) = schema[most].as_f64().filter(|most| found > *most) {
        problems.push(format!("{place} has {found}{unit}, and the most is {most}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn problems(path: &str, status: u16, body: Value) -> Vec<String> {
        let document = json!({
            "paths": {
                "/orders/{id}": {"get": {"responses": {
                    "200": {"content": {"application/json": {"schema": {"$ref": "#/components/schemas/Order"}}}},
                    "default": {"content": {"application/problem+json": {"schema": {"type": "object"}}}},
                }}},
                "/orders/count": {"get": {"responses": {
                    "200": {"content": {"application/json": {"schema": {"type": "integer", "minimum": 0}}}},
                }}},
            },
            "components": {"schemas": {"Order": {
                "type": "object",
                "required": ["id", "lines"],
                "properties": {
                    "id": {"type": "integer"},
                    "state": {"oneOf": [{"enum": ["new"], "type": "string"}, {"const": "sent"}]},
                    "note": {"type": ["string", "null"], "maxLength": 3},
                    "lines": {"type": "array", "items": {"type": "number"}},
                    "parent": {"anyOf": [{"$ref": "#/components/schemas/Order"}, {"type": "null"}]},
                },
            }}},
        });
        let body = body.to_string();
        check(
            &document,
            Answer {
                method: "GET",
                path,
                status,
                content_type: Some("application/json; charset=utf-8"),
                body: body.as_bytes(),
            },
        )
    }

    #[test]
    fn answers_are_compared_with_the_document() {
        let good = json!({"id": 1, "lines": [1, 2.5], "state": "sent", "note": null, "parent": null, "more": true});
        assert_eq!(problems("/orders/1", 200, good), Vec::<String>::new());
        let bad = json!({"id": "1", "lines": [true], "note": "long", "parent": {"id": 2}});
        assert_eq!(
            problems("/orders/1", 200, bad),
            [
                "body.id is string, and the document has integer",
                "body.lines[0] is boolean, and the document has number",
                "body.note has 4 characters, and the most is 3",
                "body.parent.lines is missing",
            ]
        );
        assert_eq!(problems("/orders/count", 200, json!(-1)).len(), 1);
        assert_eq!(
            problems("/orders/1", 201, json!({})),
            ["the status 201 is not in the document"]
        );
        assert_eq!(
            problems("/orders/1", 500, json!({})),
            ["the body is `application/json`, and the document has `application/problem+json`"]
        );
        assert!(problems("/pages", 200, json!({})).is_empty());
    }
}
