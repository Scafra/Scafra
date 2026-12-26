//! What the application receives, as an AsyncAPI document.

use std::marker::PhantomData;

use scafra::{
    extension::{Document, Extension},
    web::openapi::schemars::{
        generate::{SchemaGenerator, SchemaSettings},
        JsonSchema,
    },
    ConfigError, ConfigLoader, Settings,
};
use serde_json::{json, Map, Value};

use crate::MessagingSettings;

pub use scafra::__private::inventory;

/// Written by `#[derive(Message)]`.
pub struct MessageRecord {
    pub topic: &'static str,
    pub name: &'static str,
    /// The comment above the type.
    pub text: &'static str,
    pub schema: fn(&mut SchemaGenerator) -> Option<Value>,
}

/// Written by `#[on_message]`.
pub struct ListenerRecord {
    pub name: &'static str,
    pub topic: &'static str,
    pub group: Option<&'static str>,
    pub text: &'static str,
}

inventory::collect!(MessageRecord);
inventory::collect!(ListenerRecord);

inventory::submit! {
    Document { name: "asyncapi", write: document }
}

/// Finds the schema of a type that has one. A type without `#[derive(Schema)]`
/// compiles too, because the method of the reference is found second.
pub struct Probe<T>(PhantomData<fn() -> T>);

impl<T> Probe<T> {
    #[allow(clippy::new_without_default)]
    pub const fn new() -> Self {
        Self(PhantomData)
    }
}

pub trait Known {
    fn schema(&self, generator: &mut SchemaGenerator) -> Option<Value>;
}
impl<T: JsonSchema> Known for Probe<T> {
    fn schema(&self, generator: &mut SchemaGenerator) -> Option<Value> {
        Some(generator.subschema_for::<T>().to_value())
    }
}
pub trait Unknown {
    fn schema(&self, _generator: &mut SchemaGenerator) -> Option<Value> {
        None
    }
}
impl<T> Unknown for &Probe<T> {}

fn describe(target: &mut Value, text: &str) {
    if let Some(first) = text.lines().find(|line| !line.is_empty()) {
        target["summary"] = json!(first.trim_end_matches('.'));
    }
    if text.contains('\n') {
        target["description"] = json!(text);
    }
}

fn document(extension: &Extension, loader: &ConfigLoader) -> Result<Value, ConfigError> {
    let settings = Settings::<MessagingSettings>::load_from(loader)?;
    // The dialect that AsyncAPI has when a message does not name another.
    let mut generation = SchemaSettings::draft07();
    generation.definitions_path = "/components/schemas".into();
    generation.meta_schema = None;
    let mut generator = generation.into_generator();

    let mut messages = Map::new();
    let mut channels = Map::new();
    let mut records = inventory::iter::<MessageRecord>().collect::<Vec<_>>();
    records.sort_by_key(|record| (record.topic, record.name));
    for record in records {
        // Two modules can have a type with the same name.
        let key = if messages.contains_key(record.name) {
            format!("{}-{}", record.name, record.topic)
        } else {
            record.name.to_owned()
        };
        let schema = (record.schema)(&mut generator);
        let mut message = json!({
            "name": record.name,
            "contentType": "application/json",
            "headers": {
                "type": "object",
                "properties": {
                    crate::message::ID: {
                        "type": "string",
                        "description": "The same each time the message is delivered.",
                    },
                },
            },
            "payload": schema.unwrap_or_else(|| json!({})),
        });
        describe(&mut message, record.text);
        messages.insert(key.clone(), message);
        let channel = channels.entry(record.topic).or_insert_with(|| {
            json!({
                "address": format!("{}{}", settings.prefix, record.topic),
                "messages": {},
            })
        });
        channel["messages"][&key] = json!({"$ref": format!("#/components/messages/{key}")});
    }

    let mut operations = Map::new();
    let mut listeners = inventory::iter::<ListenerRecord>().collect::<Vec<_>>();
    listeners.sort_by_key(|listener| listener.name);
    for listener in listeners {
        let own = settings.consumers.get(listener.name);
        let is_on = own.and_then(|own| own.enabled).unwrap_or(settings.consume);
        if !is_on || !channels.contains_key(listener.topic) {
            continue;
        }
        let group = crate::consumer::group(
            &settings,
            extension.application(),
            listener.name,
            listener.group,
        );
        let mut operation = json!({
            "action": "receive",
            "channel": {"$ref": format!("#/channels/{}", listener.topic)},
            "x-consumer-group": group,
        });
        describe(&mut operation, listener.text);
        operations.insert(listener.name.to_owned(), operation);
    }

    let mut components = json!({"messages": messages});
    let schemas = generator.take_definitions(true);
    if !schemas.is_empty() {
        components["schemas"] = Value::Object(schemas);
    }
    Ok(json!({
        "asyncapi": "3.0.0",
        "info": {"title": extension.application(), "version": extension.version()},
        "defaultContentType": "application/json",
        "channels": channels,
        "operations": operations,
        "components": components,
    }))
}
