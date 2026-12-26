//! `scafra openapi diff`: changes that break programs that use the API.

use std::collections::BTreeSet;

use serde_json::{Map, Value};

const METHODS: &[&str] = &[
    "get", "put", "post", "delete", "options", "head", "patch", "trace",
];

/// References to references, and values in values.
const DEPTH: usize = 24;

/// Whether the application writes a value or reads it.
#[derive(Clone, Copy, PartialEq)]
enum Direction {
    Answer,
    Request,
}

/// Every change that a program written for `old` can notice.
pub(crate) fn breaking(old: &Value, new: &Value) -> Vec<String> {
    let mut changes = Changes {
        old,
        new,
        found: Vec::new(),
        inside: Vec::new(),
    };
    for (path, before) in object(&old["paths"]) {
        for method in METHODS {
            let Some(before) = before.get(method) else {
                continue;
            };
            let name = format!("{} {path}", method.to_uppercase());
            match find_path(new, path).and_then(|path| path.get(method)) {
                Some(after) => changes.operation(&name, before, after),
                None => changes.report(&name, "was removed"),
            }
        }
    }
    let mut seen = BTreeSet::new();
    changes.found.retain(|change| seen.insert(change.clone()));
    changes.found
}

/// What an answer has. For a stream it is the data of one event, or nothing
/// with OpenAPI 3.1, which cannot say that.
fn answer<'a>(media: &str, content: &'a Value) -> &'a Value {
    if media == "text/event-stream" {
        &content["itemSchema"]["properties"]["data"]["contentSchema"]
    } else {
        &content["schema"]
    }
}

fn object(value: &Value) -> impl Iterator<Item = (&String, &Value)> {
    value.as_object().into_iter().flatten()
}

fn list(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

/// The name of a parameter in a path can change.
fn find_path<'a>(document: &'a Value, path: &str) -> Option<&'a Value> {
    let plain = |path: &str| {
        path.split('/')
            .map(|part| if part.starts_with('{') { "{}" } else { part })
            .collect::<Vec<_>>()
            .join("/")
    };
    let wanted = plain(path);
    document["paths"].get(path).or_else(|| {
        object(&document["paths"])
            .find(|(path, _)| plain(path) == wanted)
            .map(|(_, item)| item)
    })
}

struct Changes<'a> {
    old: &'a Value,
    new: &'a Value,
    found: Vec<String>,
    /// The names of the schemas around this one. Schemas can contain
    /// themselves, and are then compared once.
    inside: Vec<&'a str>,
}

impl<'a> Changes<'a> {
    fn report(&mut self, place: &str, what: &str) {
        self.found.push(format!("{place}: {what}"));
    }

    fn operation(&mut self, name: &str, before: &'a Value, after: &'a Value) {
        let is_open = |operation: &Value| operation.get("security").is_none();
        if is_open(before) && !is_open(after) {
            self.report(name, "now needs a login");
        }
        self.parameters(name, &before["parameters"], &after["parameters"]);

        let (old_body, new_body) = (&before["requestBody"], &after["requestBody"]);
        if new_body["required"] == true && old_body["required"] != true {
            self.report(name, "now needs a body");
        }
        for (media, old_content) in object(&old_body["content"]) {
            let place = format!("{name} body");
            match new_body["content"].get(media) {
                Some(content) => self.schema(
                    &place,
                    &old_content["schema"],
                    &content["schema"],
                    Direction::Request,
                    0,
                ),
                None => self.report(&place, &format!("`{media}` is no longer read")),
            }
        }

        for (status, old_answer) in object(&before["responses"]) {
            let place = format!("{name} {status}");
            // A range such as `2XX` has the status too.
            let range = format!("{}XX", status.get(..1).unwrap_or_default());
            let answers = &after["responses"];
            let Some(new_answer) = answers.get(status).or_else(|| answers.get(range)) else {
                // Another kind of failure does not stop a program.
                if status.starts_with('2') {
                    self.report(&place, "is no longer an answer");
                }
                continue;
            };
            for (media, old_content) in object(&old_answer["content"]) {
                match new_answer["content"].get(media) {
                    Some(content) => {
                        let (old, new) = (answer(media, old_content), answer(media, content));
                        if media != "text/event-stream" || !(old.is_null() || new.is_null()) {
                            self.schema(&place, old, new, Direction::Answer, 0);
                        }
                    }
                    None => self.report(&place, &format!("`{media}` was removed")),
                }
            }
        }
    }

    fn parameters(&mut self, name: &str, before: &'a Value, after: &'a Value) {
        let find = |parameters: &'a Value, wanted: &Value| {
            list(parameters)
                .find(|known| known["name"] == wanted["name"] && known["in"] == wanted["in"])
        };
        // A parameter in the path has no name that a program sees.
        let has_name = |parameter: &&Value| parameter["in"] != "path";
        for old in list(before).filter(has_name) {
            let place = format!("{name} parameter `{}`", text(&old["name"]));
            match find(after, old) {
                None => self.report(&place, "was removed"),
                Some(new) => {
                    if new["required"] == true && old["required"] != true {
                        self.report(&place, "is now required");
                    }
                    self.schema(
                        &place,
                        &old["schema"],
                        &new["schema"],
                        Direction::Request,
                        0,
                    );
                }
            }
        }
        for new in list(after).filter(has_name) {
            if new["required"] == true && find(before, new).is_none() {
                let place = format!("{name} parameter `{}`", text(&new["name"]));
                self.report(&place, "is new and required");
            }
        }
        let in_path = |parameters: &'a Value| {
            list(parameters)
                .filter(|parameter| parameter["in"] == "path")
                .collect::<Vec<_>>()
        };
        for (old, new) in in_path(before).into_iter().zip(in_path(after)) {
            let place = format!("{name} parameter `{}`", text(&old["name"]));
            self.schema(
                &place,
                &old["schema"],
                &new["schema"],
                Direction::Request,
                0,
            );
        }
    }

    fn schema(
        &mut self,
        place: &str,
        before: &'a Value,
        after: &'a Value,
        direction: Direction,
        depth: usize,
    ) {
        if let Some(name) = before.get("$ref").and_then(Value::as_str) {
            if self.inside.contains(&name) {
                return;
            }
            self.inside.push(name);
            let before = resolve(self.old, before);
            self.schema(place, before, after, direction, depth);
            self.inside.pop();
            return;
        }
        let (before, after) = (resolve(self.old, before), resolve(self.new, after));
        if depth > DEPTH || is_anything(after) && direction == Direction::Request {
            return;
        }
        let (old_types, new_types) = (types(self.old, before), types(self.new, after));
        // Values that one side may write and the other does not know.
        let (written, known) = match direction {
            Direction::Answer => (&new_types, &old_types),
            Direction::Request => (&old_types, &new_types),
        };
        if known.is_empty() {
            if direction == Direction::Answer && !is_anything(before) {
                return;
            }
        } else if written.is_empty() || !written.iter().all(|kind| accepts(known, kind)) {
            let change = match (old_types.is_empty(), new_types.is_empty()) {
                (false, true) => "can now be anything".to_owned(),
                (true, _) => format!("is now {}", names(&new_types)),
                _ => format!("was {} and is now {}", names(&old_types), names(&new_types)),
            };
            self.report(place, &change);
            return;
        }
        self.values(place, before, after, direction);
        self.properties(place, before, after, direction, depth);
        if let (Some(old), Some(new)) = (before.get("items"), after.get("items")) {
            let place = match place.strip_suffix('`') {
                Some(field) => format!("{field}[]`"),
                None => format!("{place}[]"),
            };
            self.schema(&place, old, new, direction, depth + 1);
        }
        if let (Some(old), Some(new)) = (optional(self.old, before), optional(self.new, after)) {
            self.schema(place, old, new, direction, depth + 1);
        }
    }

    /// A list of values, such as those of an enum.
    fn values(&mut self, place: &str, before: &Value, after: &Value, direction: Direction) {
        let (old, new) = (choices(before), choices(after));
        if old.is_empty() || new.is_empty() {
            return;
        }
        // An answer can have a new value, as documented programs must expect.
        if direction == Direction::Request {
            for value in old.iter().filter(|value| !new.contains(value)) {
                self.report(place, &format!("the value {value} is no longer accepted"));
            }
        }
    }

    fn properties(
        &mut self,
        place: &str,
        before: &'a Value,
        after: &'a Value,
        direction: Direction,
        depth: usize,
    ) {
        let (old, new) = (fields(self.old, before), fields(self.new, after));
        if old.is_empty() && new.is_empty() {
            return;
        }
        let place_of = |name: &str| match place.rsplit_once(' ') {
            Some((start, last)) if last.starts_with('`') => {
                format!("{start} {}.{name}`", last.trim_end_matches('`'))
            }
            _ => format!("{place} `{name}`"),
        };
        for (name, (old_field, was_required)) in &old {
            let place = place_of(name);
            let Some((new_field, is_required)) = new.get(name) else {
                self.report(&place, "the field was removed");
                continue;
            };
            match direction {
                Direction::Answer if *was_required && !is_required => {
                    self.report(&place, "the field can now be missing");
                }
                Direction::Request if !was_required && *is_required => {
                    self.report(&place, "the field is now required");
                }
                _ => {}
            }
            self.schema(&place, old_field, new_field, direction, depth + 1);
        }
        if direction == Direction::Request {
            for (name, (_, required)) in &new {
                if *required && !old.contains_key(name) {
                    self.report(&place_of(name), "the field is new and required");
                }
            }
        }
    }
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn resolve<'a>(document: &'a Value, schema: &'a Value) -> &'a Value {
    let mut schema = schema;
    for _ in 0..DEPTH {
        let Some(target) = schema.get("$ref").and_then(Value::as_str) else {
            break;
        };
        match document.pointer(target.trim_start_matches('#')) {
            Some(found) => schema = found,
            None => break,
        }
    }
    schema
}

/// `true` and `{}` accept every value.
fn is_anything(schema: &Value) -> bool {
    schema == &Value::Bool(true) || schema.as_object().is_some_and(Map::is_empty)
}

/// The one schema in `Option<T>`, which is `anyOf: [T, null]`.
fn optional<'a>(document: &'a Value, schema: &'a Value) -> Option<&'a Value> {
    let mut parts = list(&schema["anyOf"]).filter(|part| resolve(document, part)["type"] != "null");
    let first = parts.next()?;
    parts.next().is_none().then_some(first)
}

fn parts(schema: &Value) -> impl Iterator<Item = &Value> {
    ["anyOf", "oneOf"]
        .into_iter()
        .flat_map(|key| list(&schema[key]))
}

/// `string`, `integer` and so on, with the format, such as `string (uuid)`.
fn types(document: &Value, schema: &Value) -> BTreeSet<String> {
    fn collect(document: &Value, schema: &Value, depth: usize, found: &mut BTreeSet<String>) {
        let schema = resolve(document, schema);
        let format = match text(&schema["format"]) {
            // The size of a number is not a kind of its own.
            "" | "double" | "float" => String::new(),
            format if format.starts_with("int") || format.starts_with("uint") => String::new(),
            format => format!(" ({format})"),
        };
        let mut add = |kind: &str| {
            let format = if kind == "string" {
                format.as_str()
            } else {
                ""
            };
            found.insert(format!("{kind}{format}"));
        };
        match &schema["type"] {
            Value::String(kind) => add(kind),
            Value::Array(kinds) => kinds.iter().for_each(|kind| add(text(kind))),
            _ if schema.get("const").is_some_and(Value::is_string) => add("string"),
            _ if schema.get("enum").is_some() => add("string"),
            _ if depth < DEPTH => {
                for part in parts(schema).chain(list(&schema["allOf"])) {
                    collect(document, part, depth + 1, found);
                }
            }
            _ => {}
        }
    }
    let mut found = BTreeSet::new();
    collect(document, schema, 0, &mut found);
    found
}

fn accepts(known: &BTreeSet<String>, kind: &str) -> bool {
    known.contains(kind)
        // Text of any form, and a number without decimals.
        || kind.starts_with("string (") && known.contains("string")
        || kind == "integer" && known.contains("number")
}

fn names(types: &BTreeSet<String>) -> String {
    types.iter().cloned().collect::<Vec<_>>().join(" or ")
}

fn choices(schema: &Value) -> Vec<&Value> {
    let direct = list(&schema["enum"]).chain(schema.get("const"));
    let parts = parts(schema).flat_map(|part| list(&part["enum"]).chain(part.get("const")));
    direct
        .chain(parts)
        .filter(|value| !value.is_null())
        .collect()
}

type Fields<'a> = std::collections::BTreeMap<&'a str, (&'a Value, bool)>;

/// The fields of an object, with those of `allOf`.
fn fields<'a>(document: &'a Value, schema: &'a Value) -> Fields<'a> {
    let mut found = Fields::new();
    let more = list(&schema["allOf"]).map(|part| resolve(document, part));
    for schema in std::iter::once(schema).chain(more) {
        for (name, field) in object(&schema["properties"]) {
            let required = list(&schema["required"]).any(|required| required == name);
            found.insert(name, (field, required));
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn document(product: Value, filter: Value) -> Value {
        json!({
            "paths": {"/products/{id}": {"put": {
                "parameters": [{"name": "id", "in": "path", "required": true, "schema": {"type": "integer"}}, filter],
                "requestBody": {"required": true, "content": {"application/json": {"schema": {"$ref": "#/components/schemas/Product"}}}},
                "responses": {"200": {"content": {"application/json": {"schema": {"type": "array", "items": {"$ref": "#/components/schemas/Product"}}}}}}
            }}},
            "components": {"schemas": {"Product": product}}
        })
    }

    fn product(fields: Value, required: &[&str]) -> Value {
        json!({"type": "object", "properties": fields, "required": required})
    }

    #[test]
    fn events_of_a_stream_are_compared() {
        let document = |content: Value| {
            json!({"paths": {"/prices": {"get": {"responses": {
                "200": {"content": {"text/event-stream": content}}
            }}}}})
        };
        let typed = |field: &str| {
            let data = product(json!({field: {"type": "integer"}}), &[field]);
            document(json!({"itemSchema": {"properties": {"data": {"contentSchema": data}}}}))
        };
        let text = document(json!({"schema": {"type": "string"}}));
        assert_eq!(breaking(&typed("price"), &typed("cost")).len(), 1);
        assert!(breaking(&typed("price"), &typed("price")).is_empty());
        // One of them is OpenAPI 3.1, which does not say what is sent.
        assert!(breaking(&typed("price"), &document(json!({}))).is_empty());
        assert!(breaking(&text, &typed("price")).is_empty());
    }

    #[test]
    fn removed_and_changed_fields_are_found() {
        let filter = json!({"name": "q", "in": "query", "schema": {"type": "string"}});
        let old = document(
            product(
                json!({
                    "name": {"type": "string"},
                    "price": {"type": "integer", "format": "int64"},
                    "note": {"type": ["string", "null"]},
                    "parent": {"anyOf": [{"$ref": "#/components/schemas/Product"}, {"type": "null"}]},
                    "sizes": {"type": "array", "items": {"type": "integer"}},
                }),
                &["name", "price"],
            ),
            filter.clone(),
        );
        assert_eq!(breaking(&old, &old), Vec::<String>::new());

        let mut new = document(
            product(
                json!({
                    "price": {"type": "string"},
                    "note": {"type": ["string", "null"]},
                    "parent": {"anyOf": [{"$ref": "#/components/schemas/Product"}, {"type": "null"}]},
                    "size": {"type": "integer"},
                    "sizes": {"type": "array", "items": {"type": "string"}},
                }),
                &["price", "note", "size"],
            ),
            filter,
        );
        new["paths"]["/products/{id}"]["put"]["security"] = json!([{"bearer": []}]);
        assert_eq!(
            breaking(&old, &new),
            [
                "PUT /products/{id}: now needs a login",
                "PUT /products/{id} body `name`: the field was removed",
                "PUT /products/{id} body `note`: the field is now required",
                "PUT /products/{id} body `price`: was integer and is now string",
                "PUT /products/{id} body `sizes[]`: was integer and is now string",
                "PUT /products/{id} body `size`: the field is new and required",
                "PUT /products/{id} 200[] `name`: the field was removed",
                "PUT /products/{id} 200[] `price`: was integer and is now string",
                "PUT /products/{id} 200[] `sizes[]`: was integer and is now string",
            ]
        );
    }

    #[test]
    fn additions_do_not_break_anything() {
        let filter =
            json!({"name": "q", "in": "query", "schema": {"type": "string", "format": "uuid"}});
        let wider = json!({"name": "q", "in": "query", "schema": {"type": "string"}});
        let old = document(
            product(json!({"kind": {"enum": ["a"], "type": "string"}}), &[]),
            filter,
        );
        let mut new = document(
            product(
                json!({"kind": {"enum": ["a", "b"], "type": "string"}, "more": {"type": "string"}}),
                &[],
            ),
            wider,
        );
        assert_eq!(breaking(&old, &new), Vec::<String>::new());
        assert_eq!(
            breaking(&new, &old),
            [
                "PUT /products/{id} parameter `q`: was string and is now string (uuid)",
                "PUT /products/{id} body `kind`: the value \"b\" is no longer accepted",
                "PUT /products/{id} body `more`: the field was removed",
                "PUT /products/{id} 200[] `more`: the field was removed",
            ]
        );
        // Another name in the path is the same address.
        let item = new["paths"]["/products/{id}"].take();
        new["paths"] = json!({"/products/{number}": item});
        assert_eq!(breaking(&old, &new), Vec::<String>::new());
        new["paths"] = json!({});
        assert_eq!(breaking(&old, &new), ["PUT /products/{id}: was removed"]);
    }
}
