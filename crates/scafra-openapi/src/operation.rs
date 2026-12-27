use schemars::{JsonSchema, SchemaGenerator};
use serde_json::{json, Map, Value};

use crate::SpecVersion;

/// The description of one route while it is being built.
pub struct Operation<'a> {
    generator: &'a mut SchemaGenerator,
    spec: SpecVersion,
    path_parameters: Vec<String>,
    path_schemas: Map<String, Value>,
    query: Vec<Value>,
    body: Option<Value>,
    responses: Map<String, Value>,
}

impl<'a> Operation<'a> {
    pub(crate) fn new(generator: &'a mut SchemaGenerator, path: &str, spec: SpecVersion) -> Self {
        let path_parameters = path
            .split('/')
            .filter_map(|segment| segment.strip_prefix('{')?.strip_suffix('}'))
            .map(|name| name.trim_start_matches('*').to_owned())
            .collect();
        Self {
            generator,
            spec,
            path_parameters,
            path_schemas: Map::new(),
            query: Vec::new(),
            body: None,
            responses: Map::new(),
        }
    }

    fn schema<T: JsonSchema>(&mut self) -> Value {
        self.generator.subschema_for::<T>().to_value()
    }

    /// The schema itself instead of a reference to it.
    fn inline_schema<T: JsonSchema>(&mut self) -> Value {
        T::json_schema(self.generator).to_value()
    }

    /// Adds a JSON request body.
    pub fn json_body<T: JsonSchema>(&mut self) {
        let schema = self.schema::<T>();
        self.body = Some(json!({
            "required": true,
            "content": { "application/json": { "schema": schema } }
        }));
    }

    /// Adds a request body that is a file, or a form with files.
    pub fn file_body(&mut self, media_type: &str) {
        let schema = if media_type.starts_with("multipart/") {
            json!({"type": "object"})
        } else {
            json!({"type": "string", "format": "binary"})
        };
        self.body = Some(json!({
            "required": true,
            "content": { media_type: { "schema": schema } }
        }));
    }

    /// The answer is a file.
    pub fn file_response(&mut self, status: u16, description: &str) {
        let schema = json!({"type": "string", "format": "binary"});
        self.response(
            status,
            description,
            Some(("application/octet-stream", schema)),
        );
    }

    /// Adds the types of the parameters in the path.
    pub fn path_parameters<T: JsonSchema>(&mut self) {
        let schema = self.inline_schema::<T>();
        if let Some(properties) = schema.get("properties").and_then(Value::as_object) {
            self.path_schemas.extend(properties.clone());
        } else if let Some(items) = schema.get("prefixItems").and_then(Value::as_array) {
            for (name, item) in self.path_parameters.iter().zip(items) {
                self.path_schemas.insert(name.clone(), item.clone());
            }
        } else if let [name] = self.path_parameters.as_slice() {
            self.path_schemas.insert(name.clone(), schema);
        }
    }

    /// Adds one query parameter for each field of `T`.
    pub fn query_parameters<T: JsonSchema>(&mut self) {
        let schema = self.inline_schema::<T>();
        let required = schema
            .get("required")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let Some(properties) = schema.get("properties").and_then(Value::as_object) else {
            return;
        };
        for (name, property) in properties {
            let mut property = property.clone();
            let description = property
                .as_object_mut()
                .and_then(|property| property.remove("description"));
            let mut parameter = json!({
                "name": name,
                "in": "query",
                "required": required.iter().any(|value| value == name),
                "schema": property,
            });
            if let (Some(parameter), Some(description)) = (parameter.as_object_mut(), description) {
                parameter.insert("description".to_owned(), description);
            }
            self.query.push(parameter);
        }
    }

    /// The answer is this type as JSON.
    pub fn json_response<T: JsonSchema>(&mut self, status: u16, description: &str) {
        let schema = self.schema::<T>();
        self.response(status, description, Some(("application/json", schema)));
    }

    /// The answer is text.
    pub fn text_response(&mut self, status: u16) {
        self.response(
            status,
            "OK",
            Some(("text/plain", json!({"type": "string"}))),
        );
    }

    /// The answer is a stream of events, and the data of each is this type as
    /// JSON.
    pub fn event_response<T: JsonSchema>(&mut self) {
        let schema = self.schema::<T>();
        self.events(Some(schema));
    }

    /// The answer is a stream of events of any kind.
    pub fn any_event_response(&mut self) {
        self.events(None);
    }

    fn events(&mut self, data: Option<Value>) {
        let content = if self.spec == SpecVersion::V3_2 {
            let data = match data {
                Some(schema) => json!({
                    "type": "string",
                    "contentMediaType": "application/json",
                    "contentSchema": schema,
                }),
                None => json!({"type": "string"}),
            };
            json!({"itemSchema": {
                "type": "object",
                "required": ["data"],
                "properties": {
                    "data": data,
                    "event": {"type": "string"},
                    "id": {"type": "string"},
                    "retry": {"type": "integer", "minimum": 0},
                },
            }})
        } else {
            // 3.1 has no words for the parts of a stream.
            json!({"schema": {"type": "string"}})
        };
        self.responses.insert(
            "200".to_owned(),
            json!({
                "description": "Server-sent events",
                "content": { "text/event-stream": content },
            }),
        );
    }

    /// The answer has no body.
    pub fn empty_response(&mut self, status: u16, description: &str) {
        self.response(status, description, None);
    }

    /// For a handler that chooses the status while it runs. `2XX` is a range
    /// in OpenAPI.
    pub fn any_success(&mut self) {
        let mut response = self
            .responses
            .remove("200")
            .unwrap_or_else(|| json!({ "description": "OK" }));
        response["description"] = json!("The request succeeded");
        self.responses.insert("2XX".to_owned(), response);
    }

    /// The answer is `application/problem+json`.
    pub fn problem_response(&mut self, status: u16, description: &str) {
        let existing = self
            .responses
            .get(&status.to_string())
            .and_then(|response| response["description"].as_str())
            .map(str::to_owned);
        let description = match existing {
            Some(existing) => format!("{existing}; {description}"),
            None => description.to_owned(),
        };
        self.response(
            status,
            &description,
            Some((
                "application/problem+json",
                json!({"$ref": "#/components/schemas/Problem"}),
            )),
        );
    }

    fn response(&mut self, status: u16, description: &str, content: Option<(&str, Value)>) {
        let mut response = json!({ "description": description });
        if let (Some(response), Some((media, schema))) = (response.as_object_mut(), content) {
            response.insert("content".to_owned(), json!({ media: { "schema": schema } }));
        }
        self.responses.insert(status.to_string(), response);
    }

    pub(crate) fn finish(
        mut self,
        text: &[&str],
        protected: bool,
        access: Option<&str>,
    ) -> Map<String, Value> {
        let mut result = Map::new();
        let lines = text.iter().map(|line| line.trim()).collect::<Vec<_>>();
        if let Some(summary) = lines.iter().find(|line| !line.is_empty()) {
            result.insert("summary".to_owned(), json!(summary.trim_end_matches('.')));
        }
        let description = lines.join("\n").trim().to_owned();
        if description.contains('\n') {
            result.insert("description".to_owned(), json!(description));
        }
        let mut parameters = self
            .path_parameters
            .iter()
            .map(|name| {
                json!({
                    "name": name,
                    "in": "path",
                    "required": true,
                    "schema": self.path_schemas.get(name).cloned().unwrap_or_else(|| json!({"type": "string"})),
                })
            })
            .collect::<Vec<_>>();
        parameters.append(&mut self.query);
        if !parameters.is_empty() {
            result.insert("parameters".to_owned(), Value::Array(parameters));
        }
        if self.body.is_some() || result.contains_key("parameters") {
            self.problem_response(400, "The request is not valid");
        }
        if let Some(body) = self.body.take() {
            if body["content"]["application/json"].is_object() {
                self.problem_response(422, "A field is missing or has the wrong type");
            }
            result.insert("requestBody".to_owned(), body);
        }
        if protected {
            self.problem_response(401, "Authentication is required");
            match access {
                Some(access) => {
                    self.problem_response(403, &format!("The caller needs {access}"));
                }
                None => self.problem_response(403, "The caller may not do this"),
            }
        }
        if !self.responses.keys().any(|status| status.starts_with('2')) {
            // The type of the answer has no description.
            self.responses.insert(
                "2XX".to_owned(),
                json!({ "description": "The request succeeded", "content": { "*/*": {} } }),
            );
        }
        self.responses.insert(
            "default".to_owned(),
            json!({
                "description": "Any other failure",
                "content": { "application/problem+json": { "schema": { "$ref": "#/components/schemas/Problem" } } }
            }),
        );
        self.responses.sort_keys();
        result.insert("responses".to_owned(), Value::Object(self.responses));
        result
    }
}
