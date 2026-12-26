//! OpenAI and the servers that speak like it.

use scafra_client::{Client, Clients, Method};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{
    events::Events,
    model::{File, Show, ToolCall, Turn},
    AiError, AiSettings, Embedder, Model, ModelReply, ModelRequest, Provider, Stop, Usage,
};

const URL: &str = "https://api.openai.com/v1";

pub(crate) struct Openai {
    client: Client,
    provider: Provider,
    limit: std::time::Duration,
}

impl Openai {
    pub(crate) fn new(settings: &AiSettings, clients: &Clients) -> Result<Self, AiError> {
        let key = settings.api_key.as_ref().map(|key| ("authorization", key));
        let url =
            match (&settings.url, settings.provider) {
                (Some(url), _) => url.as_str(),
                (None, Provider::Openai) => URL,
                (None, _) => return Err(AiError::Setup(
                    "`ai.provider: compatible` needs `ai.url`, such as http://localhost:11434/v1"
                        .to_owned(),
                )),
            };
        Ok(Self {
            client: clients.client_with("ai", settings.connection(url, key))?,
            provider: settings.provider,
            limit: settings.part_timeout(),
        })
    }

    fn body(&self, request: &ModelRequest) -> Value {
        let system = request.system.iter();
        let mut messages = system
            .map(|system| json!({"role": "system", "content": system}))
            .collect::<Vec<_>>();
        for turn in &request.turns {
            write(turn, &mut messages);
        }
        // Only OpenAI itself has the new name, and it refuses the old one.
        let limit = match self.provider {
            Provider::Openai => "max_completion_tokens",
            _ => "max_tokens",
        };
        let mut body = json!({
            "model": request.model,
            limit: request.max_tokens,
            "stream": true,
            "stream_options": {"include_usage": true},
            "messages": messages,
        });
        if !request.tools.is_empty() {
            let tools = request.tools.iter().map(|tool| {
                let function = json!({
                    "name": tool.name,
                    "description": tool.description,
                    "parameters": tool.input,
                });
                json!({"type": "function", "function": function})
            });
            body["tools"] = tools.collect();
        }
        if let Some(effort) = &request.effort {
            body["reasoning_effort"] = json!(effort);
        }
        if let Some(schema) = &request.schema {
            let schema = json!({"name": "answer", "strict": true, "schema": schema});
            body["response_format"] = json!({"type": "json_schema", "json_schema": schema});
        }
        body
    }
}

fn write(turn: &Turn, messages: &mut Vec<Value>) {
    match turn {
        Turn::User { text, files } if files.is_empty() => {
            messages.push(json!({"role": "user", "content": text}));
        }
        Turn::User { text, files } => {
            let mut content = files.iter().map(file).collect::<Vec<_>>();
            content.push(json!({"type": "text", "text": text}));
            messages.push(json!({"role": "user", "content": content}));
        }
        Turn::Model { text, calls, .. } => {
            let mut message = json!({"role": "assistant", "content": text});
            if !calls.is_empty() {
                let calls = calls.iter().map(|call| {
                    let input = call.input.to_string();
                    let function = json!({"name": call.name, "arguments": input});
                    json!({"id": call.id, "type": "function", "function": function})
                });
                message["tool_calls"] = calls.collect();
            }
            messages.push(message);
        }
        Turn::Tools { results } => messages.extend(results.iter().map(
            |result| json!({"role": "tool", "tool_call_id": result.id, "content": result.text}),
        )),
    }
}

fn file(file: &File) -> Value {
    let address = format!("data:{};base64,{}", file.media_type, file.data);
    if file.is_picture() {
        json!({"type": "image_url", "image_url": {"url": address}})
    } else {
        json!({"type": "file", "file": {"filename": "document.pdf", "file_data": address}})
    }
}

#[async_trait::async_trait]
impl Model for Openai {
    fn provider(&self) -> &'static str {
        match self.provider {
            Provider::Openai => "openai",
            _ => "compatible",
        }
    }

    async fn answer(
        &self,
        request: &ModelRequest,
        text: &mut dyn Show,
    ) -> Result<ModelReply, AiError> {
        let call = self
            .client
            .call(Method::POST, "/chat/completions")
            .timeout(self.limit)
            .json(&self.body(request))?;
        let mut events = Events::new(call.stream().await?);
        let mut answer = Written::default();
        while let Some(event) = events.next().await? {
            answer.read(&event, text)?;
        }
        answer.done()
    }
}

#[derive(Default)]
struct Written {
    text: String,
    /// Each with its input as text.
    calls: Vec<(String, String, String)>,
    refusal: bool,
    stop: Option<String>,
    usage: Usage,
}

impl Written {
    fn read(&mut self, event: &Value, text: &mut dyn Show) -> Result<(), AiError> {
        if let Some(error) = event.get("error").filter(|error| !error.is_null()) {
            let kind = error["type"].as_str().unwrap_or("error");
            return Err(AiError::Interrupted(kind.to_owned()));
        }
        if let Some(input) = event["usage"]["prompt_tokens"].as_u64() {
            let usage = &event["usage"];
            let cached = usage["prompt_tokens_details"]["cached_tokens"].as_u64();
            self.usage.cached = cached.unwrap_or(0);
            self.usage.input = input.saturating_sub(self.usage.cached);
            self.usage.output = usage["completion_tokens"].as_u64().unwrap_or(0);
        }
        let choice = &event["choices"][0];
        let delta = &choice["delta"];
        if let Some(more) = delta["content"].as_str().filter(|more| !more.is_empty()) {
            self.text.push_str(more);
            text.show(more);
        }
        self.refusal |= delta["refusal"]
            .as_str()
            .is_some_and(|text| !text.is_empty());
        for part in delta["tool_calls"].as_array().into_iter().flatten() {
            let index = part["index"]
                .as_u64()
                .and_then(|index| usize::try_from(index).ok());
            let index = index.unwrap_or(self.calls.len());
            // A server cannot make us keep room for calls that do not come.
            if index > self.calls.len() {
                return Err(AiError::Interrupted("a tool is missing".to_owned()));
            }
            if index == self.calls.len() {
                self.calls.push(Default::default());
            }
            let Some((id, name, input)) = self.calls.get_mut(index) else {
                continue;
            };
            let function = &part["function"];
            for (place, more) in [
                (id, &part["id"]),
                (name, &function["name"]),
                (input, &function["arguments"]),
            ] {
                place.push_str(more.as_str().unwrap_or_default());
            }
        }
        if let Some(stop) = choice["finish_reason"].as_str() {
            self.stop = Some(stop.to_owned());
        }
        Ok(())
    }

    fn done(self) -> Result<ModelReply, AiError> {
        let stop = match self.stop.as_deref() {
            _ if self.refusal => Stop::Refused(None),
            Some("content_filter") => Stop::Refused(Some("content_filter".to_owned())),
            // Some servers say `stop` for both.
            Some("stop" | "tool_calls") if !self.calls.is_empty() => Stop::Tools,
            Some("stop") => Stop::End,
            Some("length") => Stop::Length,
            Some(other) => Stop::Other(other.to_owned()),
            None => return Err(AiError::Interrupted("the connection ended".to_owned())),
        };
        let mut calls = Vec::new();
        if stop == Stop::Tools {
            for (id, name, input) in self.calls {
                let input = if input.trim().is_empty() {
                    "{}"
                } else {
                    &input
                };
                // The tool says what is wrong with it, and the model can mend it.
                let input = serde_json::from_str(input).unwrap_or(Value::Null);
                calls.push(ToolCall { id, name, input });
            }
        }
        Ok(ModelReply {
            text: self.text,
            calls,
            stop,
            usage: self.usage,
            original: None,
        })
    }
}

/// A server with `/embeddings`.
pub(crate) struct OpenaiEmbedder {
    client: Client,
    model: String,
    dimensions: Option<u32>,
    batch: usize,
}

impl OpenaiEmbedder {
    /// `None` when no model is configured.
    pub(crate) fn new(settings: &AiSettings, clients: &Clients) -> Result<Option<Self>, AiError> {
        let own = &settings.embeddings;
        if own.model.is_empty() {
            return Ok(None);
        }
        let url = own.url.as_deref().unwrap_or(URL);
        let key = own.api_key.as_ref().map(|key| ("authorization", key));
        let mut connection = settings.connection(url, key);
        connection.retries = settings.retries;
        Ok(Some(Self {
            client: clients.client_with("ai_embeddings", connection)?,
            model: own.model.clone(),
            dimensions: own.dimensions,
            batch: own.batch.max(1),
        }))
    }
}

#[derive(Deserialize)]
struct Embeddings {
    data: Vec<Embedding>,
}

#[derive(Deserialize)]
struct Embedding {
    index: usize,
    embedding: Vec<f32>,
}

#[async_trait::async_trait]
impl Embedder for OpenaiEmbedder {
    fn model(&self) -> &str {
        &self.model
    }

    async fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, AiError> {
        let mut all = Vec::with_capacity(texts.len());
        for texts in texts.chunks(self.batch) {
            let mut body = json!({"model": self.model, "input": texts, "encoding_format": "float"});
            if let Some(dimensions) = self.dimensions {
                body["dimensions"] = json!(dimensions);
            }
            // It changes nothing, so it can be sent again.
            let retry = scafra::resilience::Retry::new(3);
            let call = self.client.call(Method::POST, "/embeddings").retry(retry);
            let mut answer = call.json(&body)?.send().await?.json::<Embeddings>()?;
            answer.data.sort_by_key(|one| one.index);
            let is_whole = answer.data.len() == texts.len()
                && answer.data.iter().enumerate().all(|(at, one)| {
                    let wanted = self.dimensions.map(|wanted| wanted as usize);
                    one.index == at && wanted.is_none_or(|wanted| one.embedding.len() == wanted)
                });
            if !is_whole {
                return Err(AiError::Invalid(
                    "the vectors are not one for each text, with the dimensions in the configuration"
                        .to_owned(),
                ));
            }
            all.extend(answer.data.into_iter().map(|one| one.embedding));
        }
        Ok(all)
    }
}
