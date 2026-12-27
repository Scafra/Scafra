//! Claude, with the Messages API.

use scafra_client::{Client, Clients, Method};
use serde_json::{json, Map, Value};

use crate::{
    events::Events,
    model::{File, Original, Show, ToolCall, ToolResult, Turn},
    AiError, AiSettings, Model, ModelReply, ModelRequest, Stop, Usage,
};

const URL: &str = "https://api.anthropic.com";
const VERSION: &str = "2026-10-21";
const FALLBACK: &str = "server-side-fallback-2026-07-01";
pub(crate) const NAME: &str = "anthropic";

pub(crate) struct Anthropic {
    client: Client,
    fallback: bool,
    limit: std::time::Duration,
}

impl Anthropic {
    pub(crate) fn new(settings: &AiSettings, clients: &Clients) -> Result<Self, AiError> {
        let key = settings.api_key.as_ref().map(|key| ("x-api-key", key));
        let url = settings.url.as_deref().unwrap_or(URL);
        Ok(Self {
            client: clients.client_with("ai", settings.connection(url, key))?,
            fallback: settings.refusal_fallback,
            limit: settings.part_timeout(),
        })
    }

    fn body(&self, request: &ModelRequest) -> Value {
        let messages = request.turns.iter().map(message).collect::<Vec<_>>();
        let mut body = json!({
            "model": request.model,
            "max_tokens": request.max_tokens,
            "stream": true,
            "messages": messages,
        });
        if let Some(system) = &request.system {
            body["system"] = json!(system);
        }
        if !request.tools.is_empty() {
            let tools = request.tools.iter().map(|tool| {
                json!({
                    "name": tool.name,
                    "description": tool.description,
                    "input_schema": tool.input,
                })
            });
            body["tools"] = tools.collect();
        }
        // What is said again and again is cheaper from the cache. A single
        // question would only pay for writing it.
        if request.turns.len() > 1 || !request.tools.is_empty() {
            body["cache_control"] = json!({"type": "ephemeral"});
        }
        let mut output = Map::new();
        if let Some(effort) = &request.effort {
            output.insert("effort".to_owned(), json!(effort));
        }
        if let Some(schema) = &request.schema {
            let format = json!({"type": "json_schema", "schema": schema});
            output.insert("format".to_owned(), format);
        }
        if !output.is_empty() {
            body["output_config"] = output.into();
        }
        if self.fallback {
            body["fallbacks"] = json!("default");
        }
        body
    }
}

fn message(turn: &Turn) -> Value {
    match turn {
        Turn::User { text, files } => {
            let mut content = files.iter().map(file).collect::<Vec<_>>();
            content.push(json!({"type": "text", "text": text}));
            json!({"role": "user", "content": content})
        }
        Turn::Model {
            text,
            calls,
            original,
        } => {
            // The thoughts of the model belong to the conversation, and must
            // come back as they were.
            if let Some(Original { provider, content }) = original {
                if provider == NAME {
                    return json!({"role": "assistant", "content": content});
                }
            }
            let mut content = Vec::new();
            if !text.is_empty() {
                content.push(json!({"type": "text", "text": text}));
            }
            content.extend(calls.iter().map(|call| {
                json!({"type": "tool_use", "id": call.id, "name": call.name, "input": call.input})
            }));
            json!({"role": "assistant", "content": content})
        }
        Turn::Tools { results } => {
            let result = |result: &ToolResult| {
                json!({
                    "type": "tool_result",
                    "tool_use_id": result.id,
                    "content": result.text,
                    "is_error": result.is_error,
                })
            };
            let content = results.iter().map(result).collect::<Vec<_>>();
            json!({"role": "user", "content": content})
        }
    }
}

fn file(file: &File) -> Value {
    json!({
        "type": if file.is_picture() { "image" } else { "document" },
        "source": {"type": "base64", "media_type": file.media_type, "data": file.data},
    })
}

/// Forgets the thoughts in an answer, because they belong to another prompt.
pub(crate) fn without_thoughts(content: &mut Value) {
    if let Value::Array(blocks) = content {
        blocks.retain(|block| {
            !matches!(
                block["type"].as_str(),
                Some("thinking" | "redacted_thinking")
            )
        });
    }
}

#[async_trait::async_trait]
impl Model for Anthropic {
    fn provider(&self) -> &'static str {
        NAME
    }

    async fn answer(
        &self,
        request: &ModelRequest,
        text: &mut dyn Show,
    ) -> Result<ModelReply, AiError> {
        let mut call = self
            .client
            .call(Method::POST, "/v1/messages")
            .header("anthropic-version", VERSION)?
            .timeout(self.limit)
            .json(&self.body(request))?;
        if self.fallback {
            call = call.header("anthropic-beta", FALLBACK)?;
        }
        let mut events = Events::new(call.stream().await?);
        let mut answer = Written::default();
        while let Some(event) = events.next().await? {
            if answer.read(&event, text)? {
                return answer.done();
            }
        }
        Err(AiError::Interrupted("the connection ended".to_owned()))
    }
}

/// An answer that is being written.
#[derive(Default)]
struct Written {
    blocks: Vec<Value>,
    /// The input of a tool comes as pieces of JSON.
    pieces: String,
    stop: Option<String>,
    category: Option<String>,
    usage: Usage,
}

impl Written {
    /// Answers with `true` at the end.
    fn read(&mut self, event: &Value, text: &mut dyn Show) -> Result<bool, AiError> {
        match event["type"].as_str().unwrap_or_default() {
            "message_start" => self.count(&event["message"]["usage"]),
            "content_block_start" => {
                self.pieces.clear();
                self.blocks.push(event["content_block"].clone());
            }
            "content_block_delta" => {
                let delta = &event["delta"];
                let kind = delta["type"].as_str().unwrap_or_default();
                match kind {
                    "text_delta" => {
                        self.add("text", &delta["text"]);
                        text.show(delta["text"].as_str().unwrap_or_default());
                    }
                    "thinking_delta" => self.add("thinking", &delta["thinking"]),
                    "signature_delta" => self.add("signature", &delta["signature"]),
                    "input_json_delta" => {
                        let piece = delta["partial_json"].as_str();
                        self.pieces.push_str(piece.unwrap_or_default());
                    }
                    _ => {}
                }
            }
            "content_block_stop" if !self.pieces.is_empty() => {
                // Without its end the input is not used, as `stop` says then.
                if let (Some(block), Ok(input)) =
                    (self.blocks.last_mut(), serde_json::from_str(&self.pieces))
                {
                    block["input"] = input;
                }
            }
            "message_delta" => {
                let delta = &event["delta"];
                self.stop = delta["stop_reason"].as_str().map(str::to_owned);
                let category = &delta["stop_details"]["category"];
                self.category = category.as_str().map(str::to_owned);
                self.count(&event["usage"]);
            }
            "message_stop" => return Ok(true),
            "error" => {
                let kind = event["error"]["type"].as_str().unwrap_or("error");
                return Err(AiError::Interrupted(kind.to_owned()));
            }
            _ => {}
        }
        Ok(false)
    }

    /// The numbers are for the whole answer until now, not for one event.
    fn count(&mut self, usage: &Value) {
        let read = |name: &str| usage[name].as_u64();
        if let Some(input) = read("input_tokens") {
            self.usage.input = input + read("cache_creation_input_tokens").unwrap_or(0);
        }
        if let Some(cached) = read("cache_read_input_tokens") {
            self.usage.cached = cached;
        }
        if let Some(output) = read("output_tokens") {
            self.usage.output = output;
        }
    }

    fn add(&mut self, name: &str, more: &Value) {
        let Some(Value::Object(block)) = self.blocks.last_mut() else {
            return;
        };
        let more = more.as_str().unwrap_or_default();
        match block.get_mut(name) {
            Some(Value::String(text)) => text.push_str(more),
            _ => {
                block.insert(name.to_owned(), more.into());
            }
        }
    }

    fn done(self) -> Result<ModelReply, AiError> {
        let stop = match self.stop.as_deref() {
            Some("end_turn" | "stop_sequence") => Stop::End,
            Some("tool_use") => Stop::Tools,
            Some("max_tokens" | "model_context_window_exceeded") => Stop::Length,
            Some("refusal") => Stop::Refused(self.category),
            Some("schema_enforcement_failed") => Stop::Schema,
            other => Stop::Other(other.unwrap_or("nothing").to_owned()),
        };
        let of = |kind: &'static str| {
            let blocks = self.blocks.iter();
            blocks.filter(move |block| block["type"] == kind)
        };
        let text = |block: &Value| block["text"].as_str().unwrap_or_default().to_owned();
        let word = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        let call = |block: &Value| ToolCall {
            id: word(&block["id"]),
            name: word(&block["name"]),
            input: block["input"].clone(),
        };
        // Tools run only when the answer is whole.
        let calls = (stop == Stop::Tools).then(|| of("tool_use").map(call).collect());
        Ok(ModelReply {
            text: of("text").map(text).collect(),
            calls: calls.unwrap_or_default(),
            stop,
            usage: self.usage,
            original: Some(Value::Array(self.blocks.clone())),
        })
    }
}
