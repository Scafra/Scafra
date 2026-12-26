//! A client for browsers, Node, Deno and Bun, without dependencies.

use std::fmt::Write as _;

use super::model::{Api, Content, Field, Kind, Operation, Shape, Type};
use crate::generate::{pascal, snake};

/// The parts that every client has.
const BASE: &str = include_str!("client.ts");

fn camel(name: &str) -> String {
    let name = pascal(&snake(name));
    let mut letters = name.chars();
    match letters.next() {
        Some(first) if first.is_ascii_digit() => format!("_{name}"),
        Some(first) => first.to_lowercase().chain(letters).collect(),
        None => "value".to_owned(),
    }
}

/// Every text can be the name of a field when it is in quotes.
fn key(name: &str) -> String {
    let is_word = name
        .chars()
        .all(|letter| letter.is_ascii_alphanumeric() || letter == '_')
        && !name.starts_with(|first: char| first.is_ascii_digit())
        && !name.is_empty();
    if is_word {
        name.to_owned()
    } else {
        text(name)
    }
}

/// JSON is also TypeScript.
fn text(value: &str) -> String {
    serde_json::Value::from(value).to_string()
}

fn comment(description: Option<&str>, indent: &str) -> String {
    let Some(description) = description else {
        return String::new();
    };
    let description = description.replace("*/", "* /");
    let lines = description.lines().map(str::trim).collect::<Vec<_>>();
    match lines.as_slice() {
        [only] => format!("{indent}/** {only} */\n"),
        lines => {
            let lines = lines
                .iter()
                .map(|line| format!("{indent} * {line}").trim_end().to_owned() + "\n");
            format!("{indent}/**\n{}{indent} */\n", lines.collect::<String>())
        }
    }
}

fn type_of(shape: &Shape) -> String {
    match shape {
        Shape::Text(_) | Shape::Bytes => "string".to_owned(),
        Shape::Integer(_) | Shape::Number => "number".to_owned(),
        Shape::Boolean => "boolean".to_owned(),
        Shape::Any => "unknown".to_owned(),
        Shape::List(inner) => format!("Array<{}>", type_of(inner)),
        Shape::Map(inner) => format!("Record<string, {}>", type_of(inner)),
        Shape::Named(name) => name.clone(),
    }
}

fn field(field: &Field, indent: &str) -> String {
    let optional = if field.required { "" } else { "?" };
    let null = if field.nullable { " | null" } else { "" };
    format!(
        "{}{indent}{}{optional}: {}{null};\n",
        comment(field.description.as_deref(), indent),
        key(&field.name),
        type_of(&field.shape)
    )
}

fn declaration(known: &Type) -> String {
    let name = &known.name;
    let mut code = format!("\n{}", comment(known.description.as_deref(), ""));
    match &known.kind {
        Kind::Object(fields) => {
            let fields = fields.iter().map(|one| field(one, "  "));
            let _ = writeln!(
                code,
                "export interface {name} {{\n{}}}",
                fields.collect::<String>()
            );
        }
        Kind::Choice(values) => {
            let values = values.iter().map(|value| text(value));
            let _ = writeln!(
                code,
                "export type {name} = {};",
                values.collect::<Vec<_>>().join(" | ")
            );
        }
        Kind::Union(shapes) => {
            let shapes = shapes.iter().map(type_of).collect::<Vec<_>>();
            let _ = writeln!(code, "export type {name} = {};", shapes.join(" | "));
        }
        Kind::Alias(shape) => {
            let _ = writeln!(code, "export type {name} = {};", type_of(shape));
        }
    }
    code
}

/// For `exactOptionalPropertyTypes`: a value that may be missing is accepted.
fn or_undefined(needed: bool) -> &'static str {
    if needed {
        ""
    } else {
        " | undefined"
    }
}

pub(super) fn client(api: &Api) -> String {
    let title = api.title.replace("*/", "* /");
    let types = api.types.iter().map(declaration).collect::<String>();
    let mut methods = String::new();
    for operation in &api.operations {
        methods.push_str(&method(api, operation));
    }
    BASE.replace("__TITLE__", title.trim())
        .replace("// __TYPES__\n", &types)
        .replace("    // __METHODS__\n", &methods)
}

fn method(api: &Api, operation: &Operation) -> String {
    // One object, so arguments have names where they are used.
    let mut fields = String::new();
    let mut all_optional = true;
    let mut path = format!("`{}`", operation.path.replace('`', ""));
    for one in &operation.in_path {
        let name = camel(&one.name);
        let _ = write!(fields, "{name}: {}; ", type_of(&one.shape));
        path = path.replacen(
            &format!("{{{}}}", one.name),
            &format!("${{part(input.{name})}}"),
            1,
        );
        all_optional = false;
    }
    let mut request = String::new();
    if let Some(query) = &operation.query {
        let needed = matches!(api.find(query), Some(Type { kind: Kind::Object(fields), .. })
            if fields.iter().any(|field| field.required));
        all_optional &= !needed;
        let _ = write!(
            fields,
            "query{}: {query}{}; ",
            if needed { "" } else { "?" },
            or_undefined(needed)
        );
        request.push_str(", query: input.query");
    }
    if !operation.headers.is_empty() {
        let needed = operation.headers.iter().any(|header| header.required);
        all_optional &= !needed;
        let mut headers = String::new();
        for header in &operation.headers {
            let optional = if header.required { "" } else { "?" };
            let ty = type_of(&header.shape);
            let _ = write!(headers, "{}{optional}: {ty}; ", key(&header.name));
        }
        let _ = write!(
            fields,
            "headers{}: {{ {headers}}}{}; ",
            if needed { "" } else { "?" },
            or_undefined(needed)
        );
        request.push_str(", headers: input.headers");
    }
    let body = match &operation.body {
        Content::Nothing => None,
        Content::Json(shape) => Some((type_of(shape), "json")),
        Content::Form(shape) => Some((type_of(shape), "form")),
        Content::Text => Some(("string".to_owned(), "text")),
        Content::Raw => Some(("BodyInit".to_owned(), "raw")),
    };
    if let Some((ty, kind)) = body {
        let optional = if operation.needs_body { "" } else { "?" };
        all_optional &= !operation.needs_body;
        let _ = write!(
            fields,
            "body{optional}: {ty}{}; ",
            or_undefined(operation.needs_body)
        );
        let _ = write!(request, ", {kind}: input.body");
    }
    let (answer, read) = match &operation.answer {
        Content::Nothing => ("void".to_owned(), "nothing"),
        Content::Json(shape) | Content::Form(shape) => (type_of(shape), "json"),
        Content::Text => ("string".to_owned(), "text"),
        Content::Raw => ("Response".to_owned(), "raw"),
    };
    let input = match (fields.is_empty(), all_optional) {
        (true, _) => String::new(),
        (false, true) => format!("input: {{ {fields}}} = {{}}, "),
        (false, false) => format!("input: {{ {fields}}}, "),
    };
    format!(
        "{}    {}({input}init?: RequestInit): Promise<{answer}> {{\n      return call({}, {path}, {}, {{ init{request} }});\n    }},\n",
        comment(operation.summary.as_deref(), "    "),
        camel(&operation.name),
        text(&operation.method.to_uppercase()),
        text(read),
    )
}
