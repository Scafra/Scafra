//! Types with Serde, and routes or a client that use them.

use std::{collections::BTreeSet, fmt::Write as _};

use super::model::{Api, Content, Field, Kind, Operation, Shape, Text, Type};
use crate::generate::{pascal, snake};

const WORDS: &[&str] = &[
    "abstract", "as", "async", "await", "become", "box", "break", "const", "continue", "do", "dyn",
    "else", "enum", "extern", "false", "final", "fn", "for", "gen", "if", "impl", "in", "let",
    "loop", "macro", "match", "mod", "move", "mut", "override", "priv", "pub", "ref", "return",
    "static", "struct", "trait", "true", "try", "type", "typeof", "unsafe", "unsized", "use",
    "virtual", "where", "while", "yield",
];
/// Words that cannot be escaped, and names that the generated code uses.
const TAKEN: &[&str] = &["self", "super", "crate", "query", "body", "_"];

/// A name of a function, a field or an argument.
fn word(name: &str) -> String {
    let name = snake(name);
    if name.is_empty() {
        return "value".to_owned();
    }
    if name.starts_with(|first: char| first.is_ascii_digit()) {
        return format!("n{name}");
    }
    if WORDS.contains(&&*name) {
        return format!("r#{name}");
    }
    if TAKEN.contains(&&*name) {
        return format!("{name}_");
    }
    name
}

fn comment(text: Option<&str>, indent: &str) -> String {
    let mut written = String::new();
    for line in text.into_iter().flat_map(str::lines) {
        let _ = writeln!(
            written,
            "{}",
            format!("{indent}/// {}", line.trim()).trim_end()
        );
    }
    written
}

fn type_of(shape: &Shape) -> String {
    match shape {
        Shape::Text(Text::Plain) => "String".to_owned(),
        Shape::Text(Text::Uuid) => "Uuid".to_owned(),
        Shape::Text(Text::Date) => "NaiveDate".to_owned(),
        Shape::Text(Text::DateTime) => "DateTime<Utc>".to_owned(),
        Shape::Integer(name) => (*name).to_owned(),
        Shape::Number => "f64".to_owned(),
        Shape::Boolean => "bool".to_owned(),
        // In JSON it is text.
        Shape::Bytes => "String".to_owned(),
        Shape::Any => "serde_json::Value".to_owned(),
        Shape::List(inner) => format!("Vec<{}>", type_of(inner)),
        Shape::Map(inner) => format!("BTreeMap<String, {}>", type_of(inner)),
        Shape::Named(name) => name.clone(),
    }
}

/// The features of Scafra that the types need.
pub(super) fn features(api: &Api) -> Vec<&'static str> {
    let uses = |wanted: &[Text]| {
        api.shapes()
            .any(|shape| matches!(shape, Shape::Text(text) if wanted.contains(text)))
    };
    let mut features = Vec::new();
    if uses(&[Text::Uuid]) {
        features.push("uuid");
    }
    if uses(&[Text::Date, Text::DateTime]) {
        features.push("chrono");
    }
    features
}

fn imports(api: &Api, code: &str) -> String {
    let mut text = String::new();
    if code.contains("BTreeMap<") {
        text.push_str("use std::collections::BTreeMap;\n\n");
    }
    let features = features(api);
    if features.contains(&"chrono") {
        let names = [
            ("DateTime<", "DateTime"),
            ("NaiveDate", "NaiveDate"),
            ("<Utc>", "Utc"),
        ];
        let used = names.iter().filter(|(sign, _)| code.contains(sign));
        let used = used.map(|(_, name)| *name).collect::<Vec<_>>().join(", ");
        let _ = writeln!(text, "use chrono::{{{used}}};");
    }
    text.push_str("use scafra::prelude::*;\n");
    if code.contains(": Form<") {
        text.push_str("use scafra::web::axum::Form;\n");
    }
    text
}

fn uuid(api: &Api) -> &'static str {
    if features(api).contains(&"uuid") {
        "use uuid::Uuid;\n"
    } else {
        ""
    }
}

struct Derives {
    schema: bool,
    validate: bool,
}

fn types(api: &Api, derives: &Derives) -> String {
    api.types
        .iter()
        .map(|known| type_text(api, known, derives))
        .collect()
}

fn type_text(api: &Api, known: &Type, derives: &Derives) -> String {
    let mut text = format!("\n{}", comment(known.description.as_deref(), ""));
    let name = &known.name;
    let schema = if derives.schema { ", Schema" } else { "" };
    match &known.kind {
        Kind::Alias(shape) => {
            let _ = writeln!(text, "pub type {name} = {};", boxed(api, name, shape));
        }
        Kind::Object(fields) => {
            let validate = if derives.validate { ", Validate" } else { "" };
            let _ = writeln!(
                text,
                "#[derive(Debug, Clone, PartialEq, Serialize, Deserialize{schema}{validate})]"
            );
            let _ = writeln!(text, "pub struct {name} {{");
            let mut used = BTreeSet::new();
            for field in fields {
                let mut own = word(&field.name);
                while !used.insert(own.clone()) {
                    own.push('_');
                }
                text.push_str(&field_text(api, name, field, &own, derives));
            }
            text.push_str("}\n");
        }
        Kind::Choice(values) => {
            let _ = writeln!(
                text,
                "#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize{schema})]\npub enum {name} {{"
            );
            let mut used = BTreeSet::new();
            for value in values {
                let mut own = variant(value);
                while !used.insert(own.clone()) {
                    own.push('2');
                }
                if own != *value {
                    let _ = writeln!(text, "    #[serde(rename = {value:?})]");
                }
                let _ = writeln!(text, "    {own},");
            }
            text.push_str("}\n");
        }
        Kind::Union(shapes) => {
            let _ = writeln!(
                text,
                "/// The first of them that fits.\n#[derive(Debug, Clone, PartialEq, Serialize, Deserialize{schema})]\n#[serde(untagged)]\npub enum {name} {{"
            );
            let mut used = BTreeSet::new();
            for shape in shapes {
                let mut own = match shape {
                    Shape::Named(name) => name.clone(),
                    Shape::List(_) => "List".to_owned(),
                    Shape::Map(_) => "Map".to_owned(),
                    Shape::Text(_) | Shape::Bytes => "Text".to_owned(),
                    Shape::Integer(_) => "Whole".to_owned(),
                    Shape::Number => "Number".to_owned(),
                    Shape::Boolean => "Boolean".to_owned(),
                    Shape::Any => "Other".to_owned(),
                };
                while !used.insert(own.clone()) {
                    own.push('2');
                }
                let _ = writeln!(text, "    {own}({}),", boxed(api, name, shape));
            }
            text.push_str("}\n");
        }
    }
    text
}

fn variant(value: &str) -> String {
    let name = pascal(&snake(value));
    match name.chars().next() {
        None => "Empty".to_owned(),
        Some(first) if first.is_ascii_digit() => format!("N{name}"),
        Some(_) if name == "Self" => "Self_".to_owned(),
        Some(_) => name,
    }
}

fn boxed(api: &Api, name: &str, shape: &Shape) -> String {
    let text = type_of(shape);
    if api.contains_itself(name, shape) {
        format!("Box<{text}>")
    } else {
        text
    }
}

fn field_text(api: &Api, inside: &str, field: &Field, own: &str, derives: &Derives) -> String {
    let mut text = comment(field.description.as_deref(), "    ");
    if derives.validate {
        let mut rules = rules(field);
        let mut inner = &field.shape;
        while let Shape::List(item) = inner {
            inner = item;
        }
        if is_checked(api, inner) {
            rules.push("nested".to_owned());
        }
        if !rules.is_empty() {
            let _ = writeln!(text, "    #[validate({})]", rules.join(", "));
        }
    }
    let mut ty = boxed(api, inside, &field.shape);
    let mut serde = Vec::new();
    if own.trim_start_matches("r#") != field.name {
        serde.push(format!("rename = {:?}", field.name));
    }
    if field.nullable || !field.required {
        ty = format!("Option<{ty}>");
        if !field.required {
            serde.push("default".to_owned());
            serde.push("skip_serializing_if = \"Option::is_none\"".to_owned());
        }
    }
    if !serde.is_empty() {
        let _ = writeln!(text, "    #[serde({})]", serde.join(", "));
    }
    let _ = writeln!(text, "    pub {own}: {ty},");
    text
}

fn rules(field: &Field) -> Vec<String> {
    let between = |(least, most): (Option<String>, Option<String>)| {
        let least = least.map(|least| format!("min = {least}"));
        let most = most.map(|most| format!("max = {most}"));
        let both = least.into_iter().chain(most).collect::<Vec<_>>();
        (!both.is_empty()).then(|| both.join(", "))
    };
    let text = |number: Option<i64>| number.map(|number| number.to_string());
    let size = |number: Option<u64>| number.map(|number| number.to_string());
    let (length, range) = (field.rules.length, field.rules.range);
    let mut rules = Vec::new();
    match &field.shape {
        Shape::Text(Text::Plain) | Shape::List(_) => {
            if let Some(length) = between((size(length.0), size(length.1))) {
                rules.push(format!("length({length})"));
            }
            if field.rules.email {
                rules.push("email".to_owned());
            }
        }
        Shape::Integer(kind) => {
            // The type says so already.
            let least = range
                .0
                .filter(|least| !(kind.starts_with('u') && *least <= 0));
            if let Some(range) = between((text(least), text(range.1))) {
                rules.push(format!("range({range})"));
            }
        }
        _ => {}
    }
    rules
}

fn path_arguments(operation: &Operation) -> Vec<(String, String)> {
    let mut used = BTreeSet::new();
    let fields = operation.in_path.iter().map(|field| {
        let mut own = word(&field.name);
        while !used.insert(own.clone()) {
            own.push('_');
        }
        (own, type_of(&field.shape))
    });
    fields.collect()
}

/// Routes that answer `501`, with the types of the document.
pub(super) fn routes(api: &Api, has_openapi: bool) -> String {
    let mut text = String::new();
    for operation in &api.operations {
        text.push_str(&route(api, operation));
    }
    let types = types(
        api,
        &Derives {
            schema: has_openapi,
            validate: true,
        },
    );
    let body = format!("{types}{text}");
    let mut names = imports(api, &body);
    if body.contains("Bytes") {
        names.push_str("use scafra::web::axum::body::Bytes;\n");
    }
    names.push_str("use scafra::web::Problem;\nuse serde::{Deserialize, Serialize};\n");
    names.push_str(uuid(api));
    format!(
        "//! {}, from its OpenAPI document. The file is yours: write the routes, and\n//! change what you like.\n\n{names}{body}\n/// Remove it with the last route that uses it.\nfn not_written<T>() -> Result<T> {{\n    Err(Problem::new(501, \"not_written\").into())\n}}\n",
        one_line(&api.title),
    )
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn is_checked(api: &Api, shape: &Shape) -> bool {
    matches!(shape, Shape::Named(name)
        if matches!(api.find(name), Some(Type { kind: Kind::Object(_), .. })))
}

fn route(api: &Api, operation: &Operation) -> String {
    let mut text = format!("\n{}", comment(operation.summary.as_deref(), ""));
    for header in &operation.headers {
        let _ = writeln!(text, "/// Header: `{}`.", header.name);
    }
    let _ = writeln!(text, "#[{}({:?})]", operation.method, axum_path(operation));
    if operation.is_public {
        text.push_str("#[public]\n");
    }
    let mut arguments = Vec::new();
    match path_arguments(operation).as_slice() {
        [] => {}
        [(name, ty)] => arguments.push(format!("Path(_{name}): Path<{ty}>", name = plain(name))),
        many => {
            let names = many.iter().map(|(name, _)| format!("_{}", plain(name)));
            let types = many.iter().map(|(_, ty)| ty.clone());
            arguments.push(format!(
                "Path(({})): Path<({})>",
                names.collect::<Vec<_>>().join(", "),
                types.collect::<Vec<_>>().join(", ")
            ));
        }
    }
    if let Some(query) = &operation.query {
        arguments.push(format!("Valid(_query): Valid<Query<{query}>>"));
    }
    match &operation.body {
        Content::Nothing => {}
        Content::Json(shape) if is_checked(api, shape) => {
            arguments.push(format!("Valid(_body): Valid<Json<{}>>", type_of(shape)));
        }
        Content::Json(shape) => arguments.push(format!("Json(_body): Json<{}>", type_of(shape))),
        Content::Form(shape) => arguments.push(format!("Form(_body): Form<{}>", type_of(shape))),
        Content::Text => arguments.push("_body: String".to_owned()),
        Content::Raw => arguments.push("_body: Bytes".to_owned()),
    }
    let answer = match (&operation.answer, operation.status) {
        (Content::Nothing, _) => "NoContent".to_owned(),
        (Content::Json(shape), 201) => format!("Created<{}>", type_of(shape)),
        (Content::Json(shape) | Content::Form(shape), _) => format!("Json<{}>", type_of(shape)),
        (Content::Text, _) => "String".to_owned(),
        (Content::Raw, _) => "Response".to_owned(),
    };
    let _ = writeln!(
        text,
        "async fn {}({}) -> Result<{answer}> {{\n    not_written()\n}}",
        word(&operation.name),
        arguments.join(", ")
    );
    text
}

fn plain(name: &str) -> &str {
    name.trim_start_matches("r#")
}

/// The names of the values are those of the arguments.
fn axum_path(operation: &Operation) -> String {
    let mut path = operation.path.clone();
    for (field, (name, _)) in operation.in_path.iter().zip(path_arguments(operation)) {
        path = path.replacen(
            &format!("{{{}}}", field.name),
            &format!("{{{}}}", plain(&name)),
            1,
        );
    }
    path
}

/// A trait with `#[http_client]`.
pub(super) fn client(api: &Api, name: &str) -> String {
    let mut methods = String::new();
    for operation in &api.operations {
        methods.push('\n');
        methods.push_str(&comment(operation.summary.as_deref(), "    "));
        let _ = writeln!(
            methods,
            "    #[{}({:?})]",
            operation.method,
            axum_path(operation)
        );
        let mut arguments = vec!["&self".to_owned()];
        for (name, ty) in path_arguments(operation) {
            arguments.push(format!("{name}: {ty}"));
        }
        if let Some(query) = &operation.query {
            arguments.push(format!("query: Query<{query}>"));
        }
        match &operation.body {
            Content::Nothing => {}
            Content::Json(shape) => arguments.push(format!("body: Json<{}>", type_of(shape))),
            Content::Form(shape) => arguments.push(format!("body: Form<{}>", type_of(shape))),
            Content::Text | Content::Raw => arguments.push("body: String".to_owned()),
        }
        let answer = match &operation.answer {
            Content::Nothing => "NoContent".to_owned(),
            Content::Json(shape) | Content::Form(shape) => format!("Json<{}>", type_of(shape)),
            Content::Text | Content::Raw => "String".to_owned(),
        };
        let _ = writeln!(
            methods,
            "    async fn {}({}) -> Result<{answer}, ClientError>;",
            word(&operation.name),
            arguments.join(", ")
        );
    }
    let types = types(
        api,
        &Derives {
            schema: false,
            validate: false,
        },
    );
    let client = pascal(&snake(name));
    let code = format!(
        "{types}\n/// The address is `clients.{name}.url` in the configuration.\n#[http_client({name:?})]\npub trait {client} {{{}}}\n",
        methods.trim_start_matches('\n').replacen("", "\n", 1)
    );
    format!(
        "//! A client for {}. Written by `scafra openapi client`; write it again when\n//! the API has changed.\n\n{}use scafra_client::{{http_client, ClientError}};\nuse serde::{{Deserialize, Serialize}};\n{}{code}",
        one_line(&api.title),
        imports(api, &code),
        uuid(api),
    )
}
