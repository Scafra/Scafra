use std::collections::{BTreeMap, BTreeSet};

use schemars::generate::SchemaSettings;
use serde_json::{json, Map, Value};

use crate::{Operation, RouteDocumentation};

/// A page that reads the description and shows it. It loads nothing from
/// other sites, so it also works without internet access.
pub const DOCS_PAGE: &str = include_str!("docs.html");

/// The version of the format itself.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SpecVersion {
    /// What most programs read.
    #[default]
    V3_1,
    /// Also describes each event of a stream.
    V3_2,
}

/// Text in the head of the document.
#[derive(Debug, Clone, Default)]
pub struct DocumentInfo {
    /// The version of the format.
    pub spec: SpecVersion,
    /// The name of the API.
    pub title: String,
    /// The version of the API.
    pub version: String,
    /// The application accepts bearer tokens.
    pub bearer: bool,
    /// The application accepts a user name and password.
    pub basic: bool,
}

/// One route in the application.
#[derive(Debug, Clone)]
pub struct DocumentedRoute {
    /// The controller or the module.
    pub controller: &'static str,
    /// Such as `GET`.
    pub method: &'static str,
    /// The beginning of the path, from the controller.
    pub prefix: &'static str,
    /// The rest of the path.
    pub path: &'static str,
    /// Prefix and path joined.
    pub full_path: String,
    /// Whether a login is needed.
    pub protected: bool,
    /// The roles and scopes a caller needs, in words.
    pub access: Option<String>,
    /// Whether clients should stop using it.
    pub deprecated: bool,
    /// The parameter that holds the version of the API.
    pub version_parameter: Option<Value>,
}

/// Describes the given routes.
pub fn document(info: &DocumentInfo, routes: &[DocumentedRoute]) -> Value {
    let mut settings = SchemaSettings::draft2020_12();
    settings.definitions_path = "/components/schemas".into();
    settings.meta_schema = None;
    let mut generator = settings.into_generator();
    let mut paths = Map::new();
    for route in routes {
        let documentation = inventory::iter::<RouteDocumentation>().find(|documentation| {
            documentation.controller == route.controller
                && documentation.method == route.method
                && documentation.prefix == route.prefix
                && documentation.path == route.path
        });
        let mut operation = Operation::new(&mut generator, &route.full_path, info.spec);
        if let Some(documentation) = documentation {
            (documentation.describe)(&mut operation);
        }
        let mut operation = operation.finish(
            documentation.map_or(&[][..], |documentation| documentation.text),
            route.protected,
            route.access.as_deref(),
        );
        let name = route
            .controller
            .rsplit("::")
            .next()
            .unwrap_or(route.controller);
        if name != route.controller || route.controller.contains("::") {
            // Functions are grouped by the module they are written in.
            let mut segments = route.controller.rsplit("::").skip(1);
            operation.insert("tags".to_owned(), json!([segments.next().unwrap_or("api")]));
            operation.insert("operationId".to_owned(), json!(name));
        } else {
            operation.insert(
                "tags".to_owned(),
                json!([name.strip_suffix("Controller").unwrap_or(name)]),
            );
            if let Some(documentation) = documentation {
                operation.insert("operationId".to_owned(), json!(documentation.handler));
            }
        }
        if route.protected {
            let mut schemes = Vec::new();
            if info.bearer {
                schemes.push(json!({"bearer": []}));
            }
            if info.basic {
                schemes.push(json!({"basic": []}));
            }
            if !schemes.is_empty() {
                operation.insert("security".to_owned(), Value::Array(schemes));
            }
        }
        if route.deprecated {
            operation.insert("deprecated".to_owned(), json!(true));
        }
        if let Some(parameter) = &route.version_parameter {
            if let Some(parameters) = operation
                .entry("parameters")
                .or_insert_with(|| json!([]))
                .as_array_mut()
            {
                parameters.push(parameter.clone());
            }
        }
        let path = route.full_path.replace("{*", "{");
        if let Some(item) = paths
            .entry(path)
            .or_insert_with(|| json!({}))
            .as_object_mut()
        {
            let method = route.method.to_ascii_lowercase();
            // A caller can ask for all versions of a route, which a header or a
            // media type chooses.
            if let Some(Value::Object(other)) = item.get_mut(&method) {
                merge(other, operation);
            } else {
                item.insert(method, Value::Object(operation));
            }
        }
    }
    name_apart(&mut paths);
    let mut schemas = generator.take_definitions(true);
    schemas.insert("Problem".to_owned(), problem_schema());
    let mut security = Map::new();
    if info.bearer {
        security.insert(
            "bearer".to_owned(),
            json!({"type": "http", "scheme": "bearer"}),
        );
    }
    if info.basic {
        security.insert(
            "basic".to_owned(),
            json!({"type": "http", "scheme": "basic"}),
        );
    }
    let mut components = Map::new();
    components.insert("schemas".to_owned(), Value::Object(schemas));
    if !security.is_empty() {
        components.insert("securitySchemes".to_owned(), Value::Object(security));
    }
    json!({
        "openapi": match info.spec {
            SpecVersion::V3_1 => "3.1.0",
            SpecVersion::V3_2 => "3.2.0",
        },
        "info": { "title": info.title, "version": info.version },
        "paths": paths,
        "components": components,
    })
}

/// `list` of orders and `list` of customers become `orders_list` and
/// `customers_list`, because the name of an operation is only used once.
fn name_apart(paths: &mut Map<String, Value>) {
    let name_of = |operation: &Value| operation["operationId"].as_str().map(str::to_owned);
    let mut counts = BTreeMap::<String, usize>::new();
    for operation in paths
        .values()
        .filter_map(Value::as_object)
        .flat_map(Map::values)
    {
        if let Some(name) = name_of(operation) {
            *counts.entry(name).or_default() += 1;
        }
    }
    let mut used = BTreeSet::new();
    for operation in paths
        .values_mut()
        .filter_map(Value::as_object_mut)
        .flat_map(Map::values_mut)
    {
        let Some(mut name) = name_of(operation) else {
            continue;
        };
        if counts.get(&name).is_some_and(|count| *count > 1) {
            let tag = operation["tags"][0].as_str().unwrap_or("api");
            name = format!("{}_{name}", tag.to_lowercase());
        }
        let wanted = name.clone();
        let mut number = 1;
        while !used.insert(name.clone()) {
            number += 1;
            name = format!("{wanted}_{number}");
        }
        operation["operationId"] = json!(name);
    }
}

/// Adds what a second version of a route can answer and read.
fn merge(known: &mut Map<String, Value>, other: Map<String, Value>) {
    let is_deprecated = |operation: &Map<String, Value>| operation.contains_key("deprecated");
    if is_deprecated(known) != is_deprecated(&other) {
        known.remove("deprecated");
    }
    if let (Some(known), Some(Value::Object(other))) = (
        known.get_mut("responses").and_then(Value::as_object_mut),
        other.get("responses"),
    ) {
        for (status, response) in other {
            match known.get_mut(status) {
                Some(known) => merge_content(known, response),
                None => drop(known.insert(status.clone(), response.clone())),
            }
        }
        known.sort_keys();
    }
    if let (Some(known), Some(other)) = (known.get_mut("requestBody"), other.get("requestBody")) {
        merge_content(known, other);
    }
}

fn merge_content(known: &mut Value, other: &Value) {
    let Some(contents) = other["content"].as_object() else {
        return;
    };
    if !known["content"].is_object() {
        known["content"] = json!({});
    }
    for (media, content) in contents {
        let place = &mut known["content"][media];
        if place.is_null() {
            *place = content.clone();
            continue;
        }
        let (one, two) = (place["schema"].take(), &content["schema"]);
        place["schema"] = match one {
            one if one == *two => one,
            Value::Object(mut one) if one.len() == 1 && one.contains_key("anyOf") => {
                if let Some(schemas) = one["anyOf"].as_array_mut() {
                    if !schemas.contains(two) {
                        schemas.push(two.clone());
                    }
                }
                Value::Object(one)
            }
            one => json!({"anyOf": [one, two]}),
        };
    }
}

fn problem_schema() -> Value {
    json!({
        "type": "object",
        "description": "Problem details as described by RFC 9457.",
        "required": ["type", "title", "status", "code", "traceId"],
        "properties": {
            "type": { "type": "string" },
            "title": { "type": "string" },
            "status": { "type": "integer" },
            "detail": { "type": "string" },
            "code": { "type": "string", "description": "Stable classification." },
            "traceId": { "type": "string", "description": "Connects the response with the log." },
            "errors": {
                "type": "array",
                "items": {
                    "type": "object",
                    "required": ["field", "code", "message"],
                    "properties": {
                        "field": { "type": "string" },
                        "code": { "type": "string" },
                        "message": { "type": "string" }
                    }
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    // The reference selects the fallback, as in the generated code.
    #![allow(clippy::needless_borrow)]

    use super::*;
    use crate::types::probe::*;
    use axum::extract::{Json, Path, Query};

    #[derive(serde::Deserialize, schemars::JsonSchema)]
    #[allow(dead_code)]
    struct Order {
        id: i64,
        /// Free text.
        note: Option<String>,
    }

    struct Unknown;

    inventory::submit! {
        RouteDocumentation {
            controller: "shop::orders::update",
            method: "PUT",
            prefix: "",
            path: "/orders/{id}",
            handler: "update",
            text: &[" Changes an order.", "", " Only open orders."],
            describe: |operation| {
                (&Probe::<Path<i64>>::new()).input(operation);
                (&Probe::<Query<Order>>::new()).input(operation);
                (&Probe::<Json<Order>>::new()).input(operation);
                (&Probe::<Unknown>::new()).input(operation);
                (&Probe::<Result<Json<Order>, Unknown>>::new()).output(operation);
                (&Probe::<Result<Json<Order>, Unknown>>::new()).problems(operation);
            },
        }
    }

    // The reference selects the fallback, as in the generated code.
    #[allow(clippy::needless_borrow)]
    #[test]
    fn types_and_comments_become_an_operation() {
        let route = DocumentedRoute {
            controller: "shop::orders::update",
            method: "PUT",
            prefix: "",
            path: "/orders/{id}",
            full_path: "/orders/{id}".to_owned(),
            protected: true,
            access: Some("role admin".to_owned()),
            deprecated: false,
            version_parameter: None,
        };
        let document = document(
            &DocumentInfo {
                spec: SpecVersion::V3_1,
                title: "Shop".to_owned(),
                version: "1".to_owned(),
                bearer: true,
                basic: false,
            },
            &[route],
        );
        let operation = &document["paths"]["/orders/{id}"]["put"];
        assert_eq!(operation["summary"], "Changes an order");
        assert_eq!(operation["tags"][0], "orders");
        assert_eq!(operation["parameters"][0]["schema"]["type"], "integer");
        assert_eq!(operation["parameters"][2]["description"], "Free text.");
        let reference = "#/components/schemas/Order";
        assert_eq!(
            operation["requestBody"]["content"]["application/json"]["schema"]["$ref"],
            reference
        );
        assert_eq!(
            operation["responses"]["200"]["content"]["application/json"]["schema"]["$ref"],
            reference
        );
        assert!(operation["responses"]["401"].is_object());
        assert_eq!(
            operation["responses"]["403"]["description"],
            "The caller needs role admin"
        );
        assert_eq!(operation["security"], json!([{"bearer": []}]));
        assert_eq!(
            document["components"]["schemas"]["Order"]["properties"]["id"]["type"],
            "integer"
        );
    }
}
