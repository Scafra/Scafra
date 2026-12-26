//! What a document says, without the ways that it can be written.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use crate::generate::{pascal, snake};

const METHODS: [&str; 5] = ["get", "post", "put", "patch", "delete"];

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Shape {
    Text(Text),
    /// The type in Rust.
    Integer(&'static str),
    Number,
    Boolean,
    /// Bytes, such as a file.
    Bytes,
    Any,
    List(Box<Shape>),
    /// From names to values.
    Map(Box<Shape>),
    /// One of [`Api::types`].
    Named(String),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Text {
    Plain,
    Uuid,
    Date,
    DateTime,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Field {
    /// As it is sent.
    pub(super) name: String,
    pub(super) shape: Shape,
    pub(super) required: bool,
    /// The value can be `null`.
    pub(super) nullable: bool,
    pub(super) rules: Rules,
    pub(super) description: Option<String>,
}

/// Those that `#[derive(Validate)]` knows.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Rules {
    pub(super) length: (Option<u64>, Option<u64>),
    pub(super) range: (Option<i64>, Option<i64>),
    pub(super) email: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Kind {
    Object(Vec<Field>),
    /// One of some texts.
    Choice(Vec<String>),
    /// One of some types, tried in this order.
    Union(Vec<Shape>),
    /// Another name for a type.
    Alias(Shape),
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Type {
    pub(super) name: String,
    pub(super) description: Option<String>,
    pub(super) kind: Kind,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Content {
    Nothing,
    Json(Shape),
    Text,
    /// Fields of a form, without files.
    Form(Shape),
    /// Anything else, such as a file or events.
    Raw,
}

#[derive(Debug, Clone)]
pub(super) struct Operation {
    /// In snake case, and used once.
    pub(super) name: String,
    pub(super) method: &'static str,
    pub(super) path: String,
    pub(super) summary: Option<String>,
    /// In the order of the path.
    pub(super) in_path: Vec<Field>,
    /// The type with the values of the query.
    pub(super) query: Option<String>,
    pub(super) headers: Vec<Field>,
    pub(super) body: Content,
    pub(super) needs_body: bool,
    pub(super) status: u16,
    pub(super) answer: Content,
    /// The document says that everybody may call it.
    pub(super) is_public: bool,
}

#[derive(Debug, Default)]
pub(super) struct Api {
    pub(super) title: String,
    pub(super) types: Vec<Type>,
    pub(super) operations: Vec<Operation>,
    pub(super) left_out: Vec<String>,
}

impl Api {
    pub(super) fn read(document: &Value) -> Self {
        let mut reader = Reader {
            document,
            names: BTreeMap::new(),
            used: BTreeSet::new(),
            api: Self {
                title: text(&document["info"]["title"]).unwrap_or_else(|| "API".to_owned()),
                ..Self::default()
            },
        };
        let schemas = document["components"]["schemas"].as_object();
        for name in schemas.into_iter().flatten().map(|(name, _)| name) {
            let own = reader.free_name(name);
            reader.names.insert(name.clone(), own);
        }
        for (name, schema) in schemas.into_iter().flatten() {
            let own = reader.names[name].clone();
            reader.define(own, schema);
        }
        let mut operations = BTreeSet::new();
        for (path, item) in document["paths"].as_object().into_iter().flatten() {
            for method in METHODS {
                if item[method].is_object() {
                    if let Some(mut operation) = reader.operation(method, path, item) {
                        while !operations.insert(operation.name.clone()) {
                            operation.name.push_str(&format!("_{method}"));
                        }
                        reader.api.operations.push(operation);
                    }
                }
            }
        }
        reader.api.keep_used_types();
        reader.api
    }

    pub(super) fn find(&self, name: &str) -> Option<&Type> {
        self.types.iter().find(|known| known.name == name)
    }

    /// Whether a value of the type can contain another one of itself, without
    /// a list between them.
    pub(super) fn contains_itself(&self, name: &str, shape: &Shape) -> bool {
        let mut seen = BTreeSet::new();
        let mut next = vec![shape];
        while let Some(shape) = next.pop() {
            let Shape::Named(inner) = shape else { continue };
            if inner == name {
                return true;
            }
            if seen.insert(inner) {
                next.extend(self.find(inner).into_iter().flat_map(Type::shapes));
            }
        }
        false
    }

    /// Those of the errors, for example, are not in any code.
    fn keep_used_types(&mut self) {
        let mut used = BTreeSet::new();
        let mut next = Vec::new();
        for operation in &self.operations {
            for content in [&operation.body, &operation.answer] {
                if let Content::Json(shape) | Content::Form(shape) = content {
                    next.push(shape.clone());
                }
            }
            let fields = operation.in_path.iter().chain(&operation.headers);
            next.extend(fields.map(|field| field.shape.clone()));
            next.extend(operation.query.clone().map(Shape::Named));
        }
        while let Some(shape) = next.pop() {
            match shape {
                Shape::List(inner) | Shape::Map(inner) => next.push(*inner),
                Shape::Named(name) if used.insert(name.clone()) => {
                    next.extend(self.find(&name).into_iter().flat_map(Type::shapes).cloned());
                }
                _ => {}
            }
        }
        self.types.retain(|known| used.contains(&known.name));
    }

    /// Every shape in a type, a path or a header.
    pub(super) fn shapes(&self) -> impl Iterator<Item = &Shape> {
        let in_operations = self
            .operations
            .iter()
            .flat_map(|operation| operation.in_path.iter().chain(&operation.headers))
            .map(|field| &field.shape);
        self.types
            .iter()
            .flat_map(Type::shapes)
            .chain(in_operations)
            .map(|mut shape| {
                while let Shape::List(inner) | Shape::Map(inner) = shape {
                    shape = inner;
                }
                shape
            })
    }
}

impl Type {
    pub(super) fn shapes(&self) -> Vec<&Shape> {
        match &self.kind {
            Kind::Object(fields) => fields.iter().map(|field| &field.shape).collect(),
            Kind::Union(shapes) => shapes.iter().collect(),
            Kind::Alias(shape) => vec![shape],
            Kind::Choice(_) => Vec::new(),
        }
    }
}

struct Reader<'a> {
    document: &'a Value,
    /// The names of the document, and ours.
    names: BTreeMap<String, String>,
    used: BTreeSet<String>,
    api: Api,
}

fn text(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

fn list(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

impl<'a> Reader<'a> {
    fn free_name(&mut self, wanted: &str) -> String {
        let wanted = pascal(&snake(wanted));
        // They would hide a type that the code uses.
        const TAKEN: [&str; 14] = [
            "Json",
            "Path",
            "Query",
            "Result",
            "Option",
            "Vec",
            "String",
            "Box",
            "Form",
            "NoContent",
            "Created",
            "Response",
            "Error",
            "ApiError",
        ];
        let mut name = wanted.clone();
        if TAKEN.contains(&&*name) || name.starts_with(|first: char| first.is_ascii_digit()) {
            name = format!("Api{name}");
        }
        let mut number = 1;
        while !self.used.insert(name.clone()) {
            number += 1;
            name = format!("{wanted}{number}");
        }
        name
    }

    /// Follows references, which can lead to others.
    fn follow(&self, mut value: &'a Value) -> &'a Value {
        for _ in 0..24 {
            let Some(place) = value["$ref"].as_str() else {
                break;
            };
            let found = place
                .strip_prefix('#')
                .and_then(|place| self.document.pointer(place));
            match found {
                Some(found) => value = found,
                None => return &Value::Null,
            }
        }
        value
    }

    fn define(&mut self, name: String, schema: &'a Value) {
        let kind = self.kind(&name, schema);
        self.api.types.push(Type {
            name,
            description: text(&schema["description"]),
            kind,
        });
    }

    fn kind(&mut self, name: &str, schema: &'a Value) -> Kind {
        if let Some(choices) = choices(schema) {
            return Kind::Choice(choices);
        }
        if schema.get("$ref").is_none() {
            let parts = without_null(schema);
            if parts.len() > 1 {
                let shapes = parts
                    .iter()
                    .enumerate()
                    .map(|(index, part)| self.shape(&format!("{name}{}", index + 1), part))
                    .collect();
                return Kind::Union(shapes);
            }
            if let Some(fields) = self.fields(name, schema) {
                return Kind::Object(fields);
            }
        }
        Kind::Alias(self.shape(&format!("{name}Value"), schema))
    }

    /// `None` when the schema is not an object with names that are known.
    fn fields(&mut self, name: &str, schema: &'a Value) -> Option<Vec<Field>> {
        let (mut found, mut required) = (Vec::new(), BTreeSet::new());
        self.collect(schema, &mut found, &mut required, 0);
        if found.is_empty() {
            return None;
        }
        let fields = found.into_iter().map(|(field, schema)| {
            let hint = format!("{name}{}", pascal(&snake(field)));
            self.field(field, schema, required.contains(field.as_str()), &hint)
        });
        Some(fields.collect())
    }

    /// Those of `allOf` too.
    fn collect(
        &self,
        schema: &'a Value,
        found: &mut Vec<(&'a String, &'a Value)>,
        required: &mut BTreeSet<&'a str>,
        depth: usize,
    ) {
        if depth > 16 {
            return;
        }
        let schema = self.follow(schema);
        for part in list(&schema["allOf"]) {
            self.collect(part, found, required, depth + 1);
        }
        for (name, value) in schema["properties"].as_object().into_iter().flatten() {
            found.retain(|(known, _)| *known != name);
            found.push((name, value));
        }
        required.extend(list(&schema["required"]).filter_map(Value::as_str));
    }

    fn field(&mut self, name: &str, schema: &'a Value, required: bool, hint: &str) -> Field {
        let plain = match without_null(schema).as_slice() {
            [only] => *only,
            _ => schema,
        };
        let whole = |key: &str| plain[key].as_i64();
        let size = |key: &str| plain[key].as_u64();
        Field {
            name: name.to_owned(),
            shape: self.shape(hint, plain),
            required,
            nullable: can_be_null(self.follow(schema)),
            rules: Rules {
                length: (
                    size("minLength")
                        .or(size("minItems"))
                        .filter(|size| *size > 0),
                    size("maxLength").or(size("maxItems")),
                ),
                range: (whole("minimum"), whole("maximum")),
                email: plain["format"] == "email",
            },
            description: text(&schema["description"]),
        }
    }

    /// `hint` is the name of a new type, if one is needed.
    fn shape(&mut self, hint: &str, schema: &'a Value) -> Shape {
        if let Some(place) = schema["$ref"].as_str() {
            let name = place.strip_prefix("#/components/schemas/");
            let name = name.map(|name| name.replace("~1", "/").replace("~0", "~"));
            return match name.and_then(|name| self.names.get(&name)) {
                Some(name) => Shape::Named(name.clone()),
                None => match self.follow(schema) {
                    Value::Null => {
                        let reason = format!("`{place}` is not in the document");
                        self.leave_out(reason);
                        Shape::Any
                    }
                    found => self.shape(hint, found),
                },
            };
        }
        let parts = without_null(schema);
        if let [only] = parts.as_slice() {
            if !std::ptr::eq(*only, schema) {
                return self.shape(hint, only);
            }
        }
        if let [only] = schema["allOf"].as_array().map_or(&[][..], Vec::as_slice) {
            if schema.get("properties").is_none() {
                return self.shape(hint, only);
            }
        }
        let is_object = schema.get("properties").is_some() || schema.get("allOf").is_some();
        if choices(schema).is_some() || parts.len() > 1 || is_object {
            let name = self.free_name(hint);
            self.define(name.clone(), schema);
            return Shape::Named(name);
        }
        let format = schema["format"].as_str().unwrap_or_default();
        match kind_of(schema) {
            "string" => match format {
                "uuid" => Shape::Text(Text::Uuid),
                "date" => Shape::Text(Text::Date),
                "date-time" => Shape::Text(Text::DateTime),
                "binary" => Shape::Bytes,
                _ => Shape::Text(Text::Plain),
            },
            "integer" => Shape::Integer(match format {
                "int32" | "int16" | "int8" => "i32",
                "uint8" | "uint16" | "uint32" => "u32",
                "uint64" | "uint" => "u64",
                _ => "i64",
            }),
            "number" => Shape::Number,
            "boolean" => Shape::Boolean,
            "array" => {
                let items = schema.get("items").unwrap_or(&Value::Null);
                Shape::List(Box::new(self.shape(&format!("{hint}Item"), items)))
            }
            "object" => match schema.get("additionalProperties") {
                Some(values @ Value::Object(_)) => {
                    Shape::Map(Box::new(self.shape(&format!("{hint}Value"), values)))
                }
                _ => Shape::Map(Box::new(Shape::Any)),
            },
            _ => Shape::Any,
        }
    }

    fn leave_out(&mut self, reason: String) {
        if !self.api.left_out.contains(&reason) {
            self.api.left_out.push(reason);
        }
    }

    fn operation(
        &mut self,
        method: &'static str,
        path: &str,
        item: &'a Value,
    ) -> Option<Operation> {
        let operation = &item[method];
        let place = format!("{} {path}", method.to_uppercase());
        let is_simple = |part: &str| {
            !part.contains(['{', '}']) || {
                let inside = part
                    .strip_prefix('{')
                    .and_then(|part| part.strip_suffix('}'));
                inside.is_some_and(|name| !name.contains(['{', '}']))
            }
        };
        if !path.split('/').all(is_simple) {
            self.leave_out(format!(
                "{place}: a part of the path is more than one value"
            ));
            return None;
        }
        let name = match text(&operation["operationId"]) {
            Some(name) => snake(&name),
            None => snake(&format!("{method} {}", path.replace(['{', '}'], ""))),
        };
        let hint = pascal(&name);

        let mut parameters = BTreeMap::<(&str, &str), &Value>::new();
        // Those of the operation come last, and win.
        for given in list(&item["parameters"]).chain(list(&operation["parameters"])) {
            let given = self.follow(given);
            if let (Some(place), Some(name)) = (given["in"].as_str(), given["name"].as_str()) {
                parameters.insert((place, name), given);
            }
        }
        let schema = |given: &'a Value| {
            let content = given["content"].as_object();
            let content = content.and_then(|content| content.values().next());
            &content.unwrap_or(given)["schema"]
        };
        let mut in_path = Vec::new();
        for part in path.split('/') {
            let Some(name) = part
                .strip_prefix('{')
                .and_then(|part| part.strip_suffix('}'))
            else {
                continue;
            };
            let given = parameters.get(&("path", name)).map(|given| schema(given));
            let hint = format!("{hint}{}", pascal(&snake(name)));
            in_path.push(self.field(name, given.unwrap_or(&Value::Null), true, &hint));
            let field = in_path.last_mut()?;
            if matches!(field.shape, Shape::Any | Shape::List(_) | Shape::Map(_)) {
                field.shape = Shape::Text(Text::Plain);
            }
        }
        let (mut query, mut headers) = (Vec::new(), Vec::new());
        for ((kind, name), given) in &parameters {
            let hint = format!("{hint}{}", pascal(&snake(name)));
            let required = given["required"] == true;
            let field = self.field(name, schema(given), required, &hint);
            match *kind {
                "query" if matches!(field.shape, Shape::List(_) | Shape::Map(_)) => {
                    self.leave_out(format!("{place}: `{name}` in the query is a list"));
                }
                "query" => query.push(field),
                "header" => headers.push(field),
                "cookie" => self.leave_out(format!("{place}: the cookie `{name}`")),
                _ => {}
            }
        }
        let query = (!query.is_empty()).then(|| {
            let name = self.free_name(&format!("{hint}Query"));
            self.api.types.push(Type {
                name: name.clone(),
                description: None,
                kind: Kind::Object(query),
            });
            name
        });

        let request = self.follow(&operation["requestBody"]);
        let body = self.content(&request["content"], &format!("{hint}Body"));
        if body == Content::Raw && request["content"].is_object() {
            self.leave_out(format!(
                "{place}: the type of the body, which is read as bytes"
            ));
        }
        let answers = operation["responses"].as_object();
        let answers = answers.into_iter().flatten();
        let (status, answer) = answers
            .filter(|(status, _)| status.starts_with('2'))
            .map(|(status, answer)| (status.parse().unwrap_or(200), answer))
            .next()
            .unwrap_or((200, &Value::Null));
        let answer = self.content(&self.follow(answer)["content"], &format!("{hint}Answer"));
        let security = operation.get("security").or(self.document.get("security"));
        Some(Operation {
            name,
            method,
            path: path.to_owned(),
            summary: text(&operation["summary"]).or(text(&operation["description"])),
            in_path,
            query,
            headers,
            needs_body: request["required"] == true,
            body,
            status,
            answer,
            is_public: security.is_some_and(|all| {
                all.as_array().is_some_and(|all| {
                    all.is_empty() || all.iter().any(|one| *one == serde_json::json!({}))
                })
            }),
        })
    }

    fn content(&mut self, content: &'a Value, hint: &str) -> Content {
        let Some(content) = content.as_object().filter(|content| !content.is_empty()) else {
            return Content::Nothing;
        };
        let of = |wanted: fn(&str) -> bool| {
            let media = content
                .iter()
                .find(|(name, _)| wanted(name.split(';').next().unwrap_or_default().trim()));
            media.map(|(_, media)| &media["schema"])
        };
        if let Some(schema) = of(|name| name == "application/json" || name.ends_with("+json")) {
            return Content::Json(self.shape(hint, schema));
        }
        if let Some(schema) = of(|name| name == "application/x-www-form-urlencoded") {
            return Content::Form(self.shape(hint, schema));
        }
        match of(|name| name == "text/plain") {
            Some(_) => Content::Text,
            None => Content::Raw,
        }
    }
}

fn kind_of(schema: &Value) -> &str {
    let kinds = &schema["type"];
    let of_list = list(kinds)
        .filter_map(Value::as_str)
        .find(|kind| *kind != "null");
    match kinds.as_str().or(of_list) {
        Some(kind) => kind,
        None if schema.get("items").is_some() => "array",
        None if schema.get("additionalProperties").is_some() => "object",
        None => "",
    }
}

fn is_null(schema: &Value) -> bool {
    schema["type"] == "null" || schema["enum"] == serde_json::json!([null])
}

fn can_be_null(schema: &Value) -> bool {
    schema["nullable"] == true
        || list(&schema["type"]).any(|kind| kind == "null")
        || ["anyOf", "oneOf"]
            .iter()
            .any(|key| list(&schema[*key]).any(is_null))
}

/// The types that a schema chooses between. The schema itself, when it does
/// not.
fn without_null(schema: &Value) -> Vec<&Value> {
    for key in ["oneOf", "anyOf"] {
        let parts: Vec<_> = list(&schema[key]).filter(|part| !is_null(part)).collect();
        // `anyOf` can also say which fields go together.
        let only_rules = |part: &&Value| {
            part.as_object()
                .is_some_and(|part| part.keys().all(|key| key == "required"))
        };
        if !parts.is_empty() && !parts.iter().all(only_rules) {
            return parts;
        }
    }
    vec![schema]
}

/// The texts of an `enum`, or of a union of constants, as `schemars` writes
/// the variants of a type in Rust with comments.
fn choices(schema: &Value) -> Option<Vec<String>> {
    if let Some(only) = schema["const"].as_str() {
        return Some(vec![only.to_owned()]);
    }
    if schema["enum"].is_array() {
        let texts = list(&schema["enum"])
            .filter(|value| !value.is_null())
            .map(|value| value.as_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()?;
        return (!texts.is_empty()).then_some(texts);
    }
    let parts = without_null(schema);
    if parts.len() < 2 {
        return None;
    }
    let all = parts.into_iter().map(choices).collect::<Option<Vec<_>>>()?;
    Some(all.concat())
}
