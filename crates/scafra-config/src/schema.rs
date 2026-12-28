//! What the application can be configured with, for spelling mistakes and for
//! editors.

use std::{collections::BTreeSet, marker::PhantomData};

use serde::Serialize;
use serde_json::{json, Map, Value as Json};
use serde_yaml::Value;

use crate::{sources::omitted_secret_fields, ConfigCapabilities, ScafraConfig};

/// One field of a type with `#[derive(Config)]`.
#[doc(hidden)]
#[derive(Debug, Clone, Copy)]
pub struct ConfigField {
    pub name: &'static str,
    pub documentation: &'static str,
    /// The type as it is written in the source.
    pub kind: &'static str,
    pub required: bool,
}

impl ConfigField {
    /// Whether the names below it are chosen by whoever writes the file. Those
    /// in the default are examples, and not the only ones.
    fn is_map(&self) -> bool {
        self.kind.replace(' ', "").contains("Map<")
    }
}

/// A section that a type with `#[derive(Config)]` owns, collected at link time.
#[doc(hidden)]
pub struct ConfigNamespace {
    pub prefix: &'static str,
    pub fields: &'static [ConfigField],
    /// `true` when not every key is known.
    pub open: bool,
    pub defaults: fn() -> Option<Value>,
}

inventory::collect!(ConfigNamespace);

impl ConfigNamespace {
    /// A section that no type describes. Its keys are never checked.
    pub const fn undescribed(prefix: &'static str) -> Self {
        Self {
            prefix,
            fields: &[],
            open: true,
            defaults: || None,
        }
    }
}

/// Finds the default of a type when it has one that can be written.
#[doc(hidden)]
pub struct DefaultsOf<T>(PhantomData<T>);

impl<T> DefaultsOf<T> {
    #[allow(clippy::new_without_default)]
    pub const fn new() -> Self {
        Self(PhantomData)
    }
}

impl<T: Default + Serialize> DefaultsOf<T> {
    pub fn defaults(&self) -> Option<Value> {
        serde_yaml::to_value(T::default()).ok()
    }
}

#[doc(hidden)]
pub trait NoDefaults {
    fn defaults(&self) -> Option<Value> {
        None
    }
}

impl<T> NoDefaults for DefaultsOf<T> {}

/// A key that nothing reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownKey {
    /// The key that nothing reads.
    pub key: String,
    /// Where it is written: a file and its line, such as
    /// `application.yaml:4`, the file alone when the line is not found, or a
    /// name such as `command line`.
    pub source: String,
    /// A key that exists and looks like it.
    pub suggestion: Option<String>,
}

impl std::fmt::Display for UnknownKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "`{}` from `{}` is unknown",
            self.key, self.source
        )?;
        match &self.suggestion {
            Some(suggestion) => write!(formatter, ". Did you mean `{suggestion}`?"),
            None => Ok(()),
        }
    }
}

/// The candidate that looks most like `name`, if any is close enough to be a
/// spelling mistake.
pub fn closest<'a>(name: &str, candidates: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let limit = (name.chars().count() / 3).clamp(1, 3);
    candidates
        .into_iter()
        .map(|candidate| (distance(name, candidate), candidate))
        .filter(|(distance, _)| (1..=limit).contains(distance))
        .min()
        .map(|(_, candidate)| candidate)
}

/// Insertions, removals, replacements and swaps of neighbours.
fn distance(left: &str, right: &str) -> usize {
    let left = left.to_lowercase().chars().collect::<Vec<_>>();
    let right = right.to_lowercase().chars().collect::<Vec<_>>();
    let mut rows = vec![vec![0; right.len() + 1]; left.len() + 1];
    for (index, row) in rows.iter_mut().enumerate() {
        row[0] = index;
    }
    rows[0] = (0..=right.len()).collect();
    for i in 1..=left.len() {
        for j in 1..=right.len() {
            let same = usize::from(left[i - 1] != right[j - 1]);
            let mut best = (rows[i - 1][j] + 1)
                .min(rows[i][j - 1] + 1)
                .min(rows[i - 1][j - 1] + same);
            if i > 1 && j > 1 && left[i - 1] == right[j - 2] && left[i - 2] == right[j - 1] {
                best = best.min(rows[i - 2][j - 2] + 1);
            }
            rows[i][j] = best;
        }
    }
    rows[left.len()][right.len()]
}

/// What may stand below a path.
enum Below {
    /// Anything, or a single value.
    Anything,
    Names(BTreeSet<String>),
}

/// The framework's own settings.
fn framework_defaults() -> Value {
    let mut value = serde_yaml::to_value(ScafraConfig::default()).unwrap_or(Value::Null);
    if let Some(mapping) = value.as_mapping_mut() {
        let mut profiles = serde_yaml::Mapping::new();
        profiles.insert("active".into(), Value::Null);
        let mut scafra = serde_yaml::Mapping::new();
        scafra.insert("profiles".into(), Value::Mapping(profiles));
        scafra.insert("import".into(), Value::Sequence(Vec::new()));
        mapping.insert("scafra".into(), Value::Mapping(scafra));
    }
    value
}

fn names(value: &Value) -> impl Iterator<Item = String> + '_ {
    value
        .as_mapping()
        .into_iter()
        .flat_map(|mapping| mapping.keys())
        .filter_map(|key| key.as_str().map(str::to_owned))
}

fn below(framework: &Value, path: &[&str]) -> Below {
    let joined = path.join(".");
    let mut found = BTreeSet::new();
    let mut open = false;
    if let Some(node) = path
        .iter()
        .try_fold(framework, |node, name| node.get(*name))
    {
        match node.as_mapping() {
            Some(mapping) if !mapping.is_empty() => {
                found.extend(names(node));
                found.extend(
                    omitted_secret_fields(&joined)
                        .iter()
                        .map(|name| (*name).to_owned()),
                );
                if joined == "server" {
                    found.insert("request_timeout_seconds".to_owned());
                }
            }
            _ => open = true,
        }
    }
    for namespace in inventory::iter::<ConfigNamespace>() {
        let prefix = namespace
            .prefix
            .split('.')
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>();
        if prefix.len() > path.len() && prefix.starts_with(path) {
            found.insert(prefix[path.len()].to_owned());
        } else if let Some(rest) = path.strip_prefix(prefix.as_slice()) {
            open |= namespace.open;
            let defaults = (namespace.defaults)();
            if rest.is_empty() {
                found.extend(namespace.fields.iter().map(|field| field.name.to_owned()));
                found.extend(defaults.iter().flat_map(names));
            } else if let Some(field) = namespace.fields.iter().find(|field| field.name == rest[0])
            {
                match defaults
                    .as_ref()
                    .and_then(|value| rest.iter().try_fold(value, |node, name| node.get(*name)))
                {
                    Some(node)
                        if !field.is_map()
                            && node.as_mapping().is_some_and(|map| !map.is_empty()) =>
                    {
                        found.extend(names(node));
                    }
                    _ => open = true,
                }
            }
        }
    }
    if open {
        Below::Anything
    } else {
        Below::Names(found)
    }
}

/// Adds every key in one file that nothing reads.
pub(crate) fn find_unknown(
    value: &Value,
    source: &str,
    capabilities: ConfigCapabilities,
    unknown: &mut Vec<UnknownKey>,
) {
    let framework = framework_defaults();
    let unavailable = unavailable_sections(capabilities);
    visit(
        &framework,
        &unavailable,
        value,
        source,
        &mut Vec::new(),
        unknown,
    );
}

/// Sections whose Cargo feature is off have their own explanation.
fn unavailable_sections(capabilities: ConfigCapabilities) -> Vec<&'static str> {
    [
        ("security", capabilities.security),
        ("actuator", capabilities.actuator),
        ("scheduler", capabilities.scheduler),
        ("bootui", capabilities.bootui),
        ("openapi", capabilities.openapi),
        ("data", capabilities.data),
    ]
    .into_iter()
    .filter_map(|(name, available)| (!available).then_some(name))
    .collect()
}

fn visit<'a>(
    framework: &Value,
    unavailable: &[&str],
    value: &'a Value,
    source: &str,
    path: &mut Vec<&'a str>,
    unknown: &mut Vec<UnknownKey>,
) {
    let Some(mapping) = value.as_mapping() else {
        return;
    };
    let Below::Names(known) = below(framework, path) else {
        return;
    };
    for (key, child) in mapping {
        let Some(key) = key.as_str() else { continue };
        if path.is_empty() && unavailable.contains(&key) {
            continue;
        }
        path.push(key);
        if known.contains(key) {
            visit(framework, unavailable, child, source, path, unknown);
        } else {
            let suggestion = closest(key, known.iter().map(String::as_str));
            let mut leaves = Vec::new();
            leaf_paths(child, &mut String::new(), &mut leaves);
            let parent = path[..path.len() - 1].join(".");
            let full = |name: &str, leaf: &str| {
                [parent.as_str(), name, leaf]
                    .into_iter()
                    .filter(|part| !part.is_empty())
                    .collect::<Vec<_>>()
                    .join(".")
            };
            unknown.extend(leaves.iter().map(|leaf| UnknownKey {
                key: full(key, leaf),
                source: source.to_owned(),
                suggestion: suggestion.map(|name| full(name, leaf)),
            }));
        }
        path.pop();
    }
}

fn leaf_paths(value: &Value, path: &mut String, leaves: &mut Vec<String>) {
    match value.as_mapping() {
        Some(mapping) if !mapping.is_empty() => {
            for (key, child) in mapping {
                let length = path.len();
                if length > 0 {
                    path.push('.');
                }
                path.push_str(key.as_str().unwrap_or("?"));
                leaf_paths(child, path, leaves);
                path.truncate(length);
            }
        }
        _ => leaves.push(path.clone()),
    }
}

/// JSON Schema for the sections the application defines. Combine it with the
/// schema of the framework, which the CLI knows.
pub fn application_schema() -> Json {
    let mut root = json!({"type": "object", "properties": {}});
    for namespace in inventory::iter::<ConfigNamespace>() {
        let mut target = &mut root;
        for part in namespace.prefix.split('.').filter(|part| !part.is_empty()) {
            let properties = &mut target["properties"];
            if properties[part].is_null() {
                properties[part] = json!({"type": "object", "properties": {}});
            }
            target = &mut target["properties"][part];
        }
        if namespace.open {
            continue;
        }
        let defaults = (namespace.defaults)();
        let mut required = Vec::new();
        for field in namespace.fields {
            let default = defaults.as_ref().and_then(|value| value.get(field.name));
            target["properties"][field.name] = describe(field, default);
            if field.required {
                required.push(field.name);
            }
        }
        if !required.is_empty() {
            // A value may come from the environment, so this is a note.
            target["description"] = json!(format!("Required: {}", required.join(", ")));
        }
    }
    close(&mut root);
    root
}

/// Objects with known properties accept no others.
fn close(schema: &mut Json) {
    let Some(properties) = schema.get_mut("properties").and_then(Json::as_object_mut) else {
        return;
    };
    if properties.is_empty() {
        return;
    }
    properties.values_mut().for_each(close);
    schema["additionalProperties"] = json!(false);
}

fn describe(field: &ConfigField, default: Option<&Value>) -> Json {
    let mut schema = if field.is_map() {
        json!({"type": "object"})
    } else {
        type_schema(field.kind).unwrap_or_else(|| infer(default))
    };
    if !field.documentation.is_empty() {
        schema["description"] = json!(field.documentation);
    }
    if let Some(default) = default.filter(|value| !value.is_null() && !value.is_mapping()) {
        if let Ok(default) = serde_json::to_value(default) {
            schema["default"] = default;
        }
    }
    schema
}

/// The schema of a type that needs no more than its name.
fn type_schema(kind: &str) -> Option<Json> {
    let kind = kind.replace(' ', "");
    let inner = |outer: &str| {
        kind.strip_prefix(outer)
            .and_then(|rest| rest.strip_prefix('<'))
            .and_then(|rest| rest.strip_suffix('>'))
    };
    if let Some(inner) = inner("Option").or_else(|| inner("std::option::Option")) {
        let mut schema = type_schema(inner)?;
        schema["type"] = json!([schema["type"], "null"]);
        return Some(schema);
    }
    if let Some(inner) = inner("Vec")
        .or_else(|| inner("BTreeSet"))
        .or_else(|| inner("HashSet"))
    {
        return Some(json!({"type": "array", "items": type_schema(inner).unwrap_or(json!({}))}));
    }
    if let Some(inner) = inner("Secret").or_else(|| inner("scafra::Secret")) {
        let mut schema = type_schema(inner)?;
        schema["writeOnly"] = json!(true);
        return Some(schema);
    }
    let unsigned = |maximum: Option<u64>| {
        let mut schema = Map::new();
        schema.insert("type".to_owned(), json!("integer"));
        schema.insert("minimum".to_owned(), json!(0));
        if let Some(maximum) = maximum {
            schema.insert("maximum".to_owned(), json!(maximum));
        }
        Json::Object(schema)
    };
    Some(match kind.as_str() {
        "bool" => json!({"type": "boolean"}),
        "u8" => unsigned(Some(u8::MAX.into())),
        "u16" => unsigned(Some(u16::MAX.into())),
        "u32" => unsigned(Some(u32::MAX.into())),
        "u64" | "u128" | "usize" => unsigned(None),
        "i8" | "i16" | "i32" | "i64" | "i128" | "isize" => json!({"type": "integer"}),
        "f32" | "f64" => json!({"type": "number"}),
        "String" | "std::string::String" | "PathBuf" | "std::path::PathBuf" | "char" => {
            json!({"type": "string"})
        }
        "Secret" | "scafra::Secret" => json!({"type": "string", "writeOnly": true}),
        _ => return None,
    })
}

/// Types the macro cannot see into are described by their default.
fn infer(default: Option<&Value>) -> Json {
    match default {
        Some(Value::Bool(_)) => json!({"type": "boolean"}),
        Some(Value::Number(number)) if number.is_f64() => json!({"type": "number"}),
        Some(Value::Number(_)) => json!({"type": "integer"}),
        Some(Value::String(_)) => json!({"type": "string"}),
        Some(Value::Sequence(_)) => json!({"type": "array"}),
        Some(Value::Mapping(mapping)) => {
            let properties = mapping
                .iter()
                .filter_map(|(key, value)| Some((key.as_str()?.to_owned(), infer(Some(value)))))
                .collect::<Map<_, _>>();
            json!({"type": "object", "properties": properties})
        }
        _ => json!({}),
    }
}

/// JSON Schema for `application.yaml`: the settings of the framework and those
/// in `application`, which comes from [`application_schema`].
#[cfg(feature = "schema")]
pub fn complete_schema(application: &Json) -> Json {
    let mut schema = serde_json::to_value(schemars::schema_for!(ScafraConfig)).unwrap_or(json!({}));
    schema["title"] = json!("Scafra application");
    schema["properties"]["scafra"] = json!({
        "type": "object",
        "properties": {"profiles": {
            "type": "object",
            "properties": {"active": {
                "description": "Profiles to use when SCAFRA_PROFILE is not set. Later ones win.",
                "type": ["string", "array"], "items": {"type": "string"}
            }},
            "additionalProperties": false
        }, "import": {
            "description": "Other places with settings, such as `folder:/etc/secrets`. Later ones win.",
            "type": ["string", "array"], "items": {"type": "string"}
        }},
        "additionalProperties": false
    });
    if let Some(sections) = application["properties"].as_object() {
        for (name, section) in sections {
            // A type may read a section of the framework. That one is complete.
            if schema["properties"][name].is_null() {
                schema["properties"][name] = section.clone();
            }
        }
    }
    schema["additionalProperties"] = json!(false);
    // Values from the environment are not in the file.
    remove_required(&mut schema);
    schema
}

#[cfg(feature = "schema")]
fn remove_required(schema: &mut Json) {
    match schema {
        Json::Object(map) => {
            if map.get("required").is_some_and(Json::is_array) {
                map.remove("required");
            }
            map.values_mut().for_each(remove_required);
        }
        Json::Array(items) => items.iter_mut().for_each(remove_required),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    inventory::submit! {
        ConfigNamespace {
            prefix: "guests",
            fields: &[ConfigField {
                name: "rooms",
                documentation: "",
                kind: "BTreeMap < String , u16 >",
                required: false,
            }],
            open: false,
            defaults: || serde_yaml::from_str("rooms: {blue: 1}").ok(),
        }
    }

    #[test]
    fn names_in_a_map_are_free_also_when_the_default_has_some() {
        let written = "guests: {rooms: {green: 2}, romos: 3}";
        let written = serde_yaml::from_str(written).expect("YAML");
        let mut unknown = Vec::new();
        find_unknown(
            &written,
            "a file",
            ConfigCapabilities::default(),
            &mut unknown,
        );
        let unknown = unknown.iter().map(ToString::to_string).collect::<Vec<_>>();
        assert_eq!(
            unknown,
            ["`guests.romos` from `a file` is unknown. Did you mean `guests.rooms`?"]
        );
        let schema = application_schema();
        assert_eq!(
            schema["properties"]["guests"]["properties"]["rooms"],
            json!({"type": "object"})
        );
    }

    #[test]
    fn a_spelling_mistake_finds_the_closest_name() {
        assert_eq!(closest("sever", ["server", "security"]), Some("server"));
        assert_eq!(closest("prot", ["port", "path"]), Some("port"));
        assert_eq!(
            closest("max_conections", ["max_connections"]),
            Some("max_connections")
        );
        assert_eq!(closest("mail", ["server", "data"]), None);
        assert_eq!(closest("port", ["port"]), None);
    }
}
