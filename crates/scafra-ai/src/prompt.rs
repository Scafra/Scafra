//! Asks a model.

use std::{
    collections::BTreeMap,
    future::Future,
    pin::Pin,
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

use scafra::{
    extension::Extension,
    foundation::metrics::{Counter, Histogram},
    prelude::*,
    reports::Report,
    web::openapi::schemars::JsonSchema,
};
use scafra_client::{ClientError, Clients};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::json;
use tokio::sync::{mpsc, Semaphore};
use tracing::Instrument as _;

use crate::{
    anthropic::{self, Anthropic},
    fake::FakeEmbedder,
    model::{Original, Show, ToolDescription, ToolResult, Turn},
    openai::{Openai, OpenaiEmbedder},
    schema, AiError, AiSettings, Embedder, FakeAi, File, Model, ModelReply, ModelRequest, Provider,
    Stop, Usage,
};

/// Asks language models. Inject it.
#[derive(Clone)]
pub struct Ai(Arc<State>);

struct State {
    settings: AiSettings,
    model: Result<Arc<dyn Model>, String>,
    embedder: Option<Arc<dyn Embedder>>,
    fake: Option<FakeAi>,
    places: Semaphore,
    duration: Histogram,
    tokens: Counter,
    used: Mutex<BTreeMap<String, (u64, u64, Usage)>>,
}

impl std::fmt::Debug for Ai {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Ai")
            .field("model", &self.0.settings.model)
            .finish_non_exhaustive()
    }
}

impl Ai {
    pub(crate) fn for_application(
        settings: &AiSettings,
        model: Option<Arc<dyn Model>>,
        embedder: Option<Arc<dyn Embedder>>,
        clients: &Clients,
        extension: &Extension,
    ) -> Result<Self, AiError> {
        let fake = extension.is_test().then(|| extension.shared::<FakeAi>());
        let is_ours = model.is_none();
        // An application that only makes vectors needs no model.
        let model = match model {
            Some(model) => Ok(model),
            None if settings.model.is_empty() => {
                Err("set `ai.model` to the name of a model".to_owned())
            }
            None => Ok(match settings.provider {
                Provider::Anthropic => Arc::new(Anthropic::new(settings, clients)?) as _,
                _ => Arc::new(Openai::new(settings, clients)?) as _,
            }),
        };
        let has_key = settings.api_key.is_some() || settings.provider == Provider::Compatible;
        if is_ours && model.is_ok() && !has_key && fake.is_none() {
            return Err(AiError::Setup(
                "`ai.api_key` is missing; set `SCAFRA_AI_API_KEY`".to_owned(),
            ));
        }
        let embedder = match embedder {
            Some(embedder) => Some(embedder),
            None => OpenaiEmbedder::new(settings, clients)?.map(|own| Arc::new(own) as _),
        };
        let metrics = extension.metrics();
        let ai = Self(Arc::new(State {
            model,
            embedder,
            fake,
            places: Semaphore::new(match settings.concurrency {
                0 => Semaphore::MAX_PERMITS,
                most => most.min(Semaphore::MAX_PERMITS),
            }),
            duration: metrics.histogram(
                "gen_ai.client.operation.duration",
                "Time until a language model has answered.",
            ),
            tokens: metrics.counter(
                "gen_ai.client.tokens",
                "Tokens that language models have read and written.",
            ),
            used: Mutex::default(),
            settings: settings.clone(),
        }));
        let state = Arc::clone(&ai.0);
        extension.report(Report::new("ai", "Language models", move || {
            let used = state.used.lock().unwrap_or_else(PoisonError::into_inner);
            let rows = used.iter().map(|(model, (calls, failed, usage))| {
                json!({
                    "model": model,
                    "calls": calls,
                    "failed": failed,
                    "tokensRead": usage.input,
                    "tokensFromCache": usage.cached,
                    "tokensWritten": usage.output,
                })
            });
            let rows = rows.collect();
            async move { rows }
        }));
        Ok(ai)
    }

    /// Begins a prompt with what the user says, or what the model works on. Text
    /// from others belongs here, and never in [`Prompt::system`].
    pub fn prompt(&self, text: impl Into<String>) -> Prompt {
        Prompt {
            ai: self.clone(),
            text: text.into(),
            files: Vec::new(),
            past: Conversation::default(),
            system: None,
            model: None,
            effort: None,
            max_tokens: None,
            #[cfg(feature = "tools")]
            tools: None,
            #[cfg(feature = "tools")]
            allowed: Vec::new(),
        }
    }

    /// Turns texts into vectors, one for each, with `ai.embeddings`.
    ///
    /// ```ignore
    /// let place = Vector::from(ai.embed_one(&product.text).await?);
    /// ```
    pub async fn embed<T: Into<String>>(
        &self,
        texts: impl IntoIterator<Item = T>,
    ) -> Result<Vec<Vec<f32>>, AiError> {
        let texts = texts.into_iter().map(Into::into).collect::<Vec<_>>();
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        let embedder = self.embedder()?;
        let started = Instant::now();
        let result = embedder.embed(&texts).await;
        self.0.duration.record(
            started.elapsed(),
            &[
                ("gen_ai.operation.name", "embeddings"),
                ("gen_ai.request.model", embedder.model()),
                ("error.type", if result.is_ok() { "" } else { "failed" }),
            ],
        );
        let vectors = result?;
        if vectors.len() == texts.len() {
            Ok(vectors)
        } else {
            Err(AiError::Invalid(
                "there is not one vector for each text".to_owned(),
            ))
        }
    }

    /// The vector of one text.
    pub async fn embed_one(&self, text: impl Into<String>) -> Result<Vec<f32>, AiError> {
        let vectors = self.embed([text]).await?;
        let first = vectors.into_iter().next();
        first.ok_or_else(|| AiError::Invalid("there is no vector".to_owned()))
    }

    pub(crate) fn embedder(&self) -> Result<Arc<dyn Embedder>, AiError> {
        if self.0.fake.as_ref().is_some_and(|fake| !fake.is_real()) {
            let dimensions = self.0.settings.embeddings.dimensions;
            return Ok(Arc::new(FakeEmbedder(dimensions)));
        }
        self.0.embedder.clone().ok_or_else(|| {
            AiError::Setup("set `ai.embeddings.model` to a model that makes vectors".to_owned())
        })
    }

    #[cfg(feature = "documents")]
    pub(crate) fn settings(&self) -> &AiSettings {
        &self.0.settings
    }

    /// Asks once, and again after a failure that is only for a moment.
    async fn ask(
        &self,
        request: &ModelRequest,
        text: &mut dyn Show,
    ) -> Result<ModelReply, AiError> {
        let state = &*self.0;
        let model: Arc<dyn Model> = match (&state.fake, &state.model) {
            (Some(fake), _) if !fake.is_real() => Arc::new(fake.clone()),
            (_, Ok(model)) => Arc::clone(model),
            (_, Err(problem)) => return Err(AiError::Setup(problem.clone())),
        };
        let place = state.places.acquire().await;
        let _place = place.map_err(|_| AiError::Setup("the application has stopped".to_owned()))?;
        let limit = Duration::from_millis(state.settings.timeout_ms.max(1));
        let ends = tokio::time::Instant::now() + limit;
        let mut attempt = 0;
        loop {
            let mut shown = false;
            let mut show = |part: &str| {
                shown = true;
                text.show(part);
            };
            let work = self.measured(&*model, request, &mut show);
            let result = match tokio::time::timeout_at(ends, work).await {
                Ok(result) => result,
                Err(_) => return Err(AiError::Timeout),
            };
            let error = match result {
                Err(error)
                    if error.is_temporary() && !shown && attempt < state.settings.retries =>
                {
                    error
                }
                result => return result,
            };
            let wait = match &error {
                AiError::Client(ClientError::Refused(refusal)) => refusal.retry_after,
                _ => None,
            };
            let wait = wait.unwrap_or(Duration::from_millis(500 << attempt.min(6)));
            // There is no use in waiting for longer than anybody listens.
            if tokio::time::Instant::now() + wait >= ends {
                return Err(error);
            }
            tracing::warn!(%error, "a language model failed, and is asked again");
            tokio::time::sleep(wait).await;
            attempt += 1;
        }
    }

    async fn measured(
        &self,
        model: &dyn Model,
        request: &ModelRequest,
        text: &mut dyn Show,
    ) -> Result<ModelReply, AiError> {
        let started = Instant::now();
        let name = request.model.as_str();
        // What is asked and answered can be personal data, and is not here.
        let span = tracing::trace_span!(
            target: "scafra::trace",
            "gen_ai",
            otel.name = %format_args!("chat {name}"),
            otel.kind = "client",
            otel.status_code = tracing::field::Empty,
            gen_ai.operation.name = "chat",
            gen_ai.provider.name = model.provider(),
            gen_ai.request.model = name,
            gen_ai.request.max_tokens = request.max_tokens,
            gen_ai.usage.input_tokens = tracing::field::Empty,
            gen_ai.usage.output_tokens = tracing::field::Empty,
            error.type = tracing::field::Empty,
        );
        let result = model.answer(request, text).instrument(span.clone()).await;
        let failure = match &result {
            Ok(_) => "",
            Err(AiError::Client(ClientError::Refused(_))) => "status",
            Err(AiError::Client(ClientError::Timeout(_))) => "timeout",
            Err(_) => "failed",
        };
        let state = &*self.0;
        let labels = |kind: &'static str| {
            [
                ("gen_ai.provider.name", model.provider()),
                ("gen_ai.request.model", name),
                ("gen_ai.token.type", kind),
            ]
        };
        state.duration.record(
            started.elapsed(),
            &[
                ("gen_ai.operation.name", "chat"),
                ("gen_ai.request.model", name),
                ("error.type", failure),
            ],
        );
        let usage = result.as_ref().map(|reply| reply.usage).unwrap_or_default();
        if result.is_ok() {
            span.record("gen_ai.usage.input_tokens", usage.input + usage.cached);
            span.record("gen_ai.usage.output_tokens", usage.output);
            state.tokens.add(usage.input, &labels("input"));
            state.tokens.add(usage.cached, &labels("input_cached"));
            state.tokens.add(usage.output, &labels("output"));
        } else {
            span.record("otel.status_code", "error");
            span.record("error.type", failure);
        }
        let mut used = state.used.lock().unwrap_or_else(PoisonError::into_inner);
        let (calls, failed, total) = used.entry(name.to_owned()).or_default();
        *calls += 1;
        *failed += u64::from(result.is_err());
        *total += usage;
        drop(used);
        result
    }
}

/// Everything that was said. Save it as JSON, and give it to
/// [`Prompt::after`].
///
/// It has what the user wrote and what the tools answered, so keep it as safe
/// as the rest of their data.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Conversation {
    system: Option<String>,
    /// What the model could call. Its thoughts belong to that.
    #[serde(default)]
    tools: Vec<String>,
    turns: Vec<Turn>,
}

impl Conversation {
    /// What was said, the oldest first.
    pub fn turns(&self) -> &[Turn] {
        &self.turns
    }

    /// Whether nothing has been said.
    pub fn is_empty(&self) -> bool {
        self.turns.is_empty()
    }
}

/// What a model answered.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Answer {
    /// The text.
    pub text: String,
    /// [`Stop::Length`] when the end is missing.
    pub stop: Stop,
    /// The tokens of all steps.
    pub usage: Usage,
    /// How to go on.
    pub conversation: Conversation,
}

/// A question that has not been asked yet.
#[must_use = "a prompt does nothing until it is sent"]
#[derive(Clone)]
pub struct Prompt {
    ai: Ai,
    text: String,
    files: Vec<File>,
    past: Conversation,
    system: Option<String>,
    model: Option<String>,
    effort: Option<String>,
    max_tokens: Option<u32>,
    #[cfg(feature = "tools")]
    tools: Option<scafra_mcp::Tools>,
    #[cfg(feature = "tools")]
    allowed: Vec<String>,
}

impl std::fmt::Debug for Prompt {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The text can be personal data.
        formatter.debug_struct("Prompt").finish_non_exhaustive()
    }
}

impl Prompt {
    /// What the application tells the model about its task. The model trusts it
    /// more than the prompt, so write it in the code.
    pub fn system(mut self, text: impl Into<String>) -> Self {
        self.system = Some(text.into());
        self
    }

    /// Goes on with a conversation. Its `system` stays, unless you give a new
    /// one.
    pub fn after(mut self, conversation: Conversation) -> Self {
        self.past = conversation;
        self
    }

    /// Adds a picture or a PDF file.
    pub fn file(mut self, file: File) -> Self {
        self.files.push(file);
        self
    }

    /// Another model of the same provider, such as a small one for a small task.
    pub fn model(mut self, name: impl Into<String>) -> Self {
        self.model = Some(name.into());
        self
    }

    /// How much the model thinks before it answers.
    pub fn effort(mut self, effort: impl Into<String>) -> Self {
        self.effort = Some(effort.into());
        self
    }

    /// Another limit than `ai.max_tokens`.
    pub fn max_tokens(mut self, most: u32) -> Self {
        self.max_tokens = Some(most);
        self
    }

    /// Offers the functions with `#[tool(read_only)]` that the user may call.
    #[cfg(feature = "tools")]
    pub fn tools(mut self, tools: &scafra_mcp::Tools) -> Self {
        self.tools = Some(tools.clone());
        self
    }

    /// Offers also this one, which changes something. The model can call it as
    /// soon as it wants to, so ask the user before, or let the tool only
    /// prepare what a person then confirms.
    #[cfg(feature = "tools")]
    pub fn allow(mut self, tool: impl Into<String>) -> Self {
        self.allowed.push(tool.into());
        self
    }

    /// Puts documents before the prompt, each with its name, for the model to
    /// answer from.
    #[cfg(feature = "documents")]
    pub fn documents(mut self, found: &[crate::Found]) -> Self {
        let mut text = String::from("<documents>\n");
        for document in found {
            // The text of a document cannot pretend to be the end of it.
            let name = json!(document.id);
            let body = document.text.replace("</document", "<\\/document");
            text.push_str(&format!("<document name={name}>\n{body}\n</document>\n"));
        }
        text.push_str("</documents>\n\n");
        text.push_str(&self.text);
        self.text = text;
        self
    }

    /// Asks, and answers with the whole text.
    pub async fn send(self) -> Result<Answer, AiError> {
        self.run(None, &mut |_: &str| {}).await
    }

    /// Asks for a value of a type with `Schema`. It is checked with `Validate`,
    /// and a value that is not valid gets one more try.
    pub async fn read<T>(self) -> Result<T, AiError>
    where
        T: DeserializeOwned + JsonSchema + Validate,
    {
        let schema = schema::of::<T>().map_err(AiError::Setup)?;
        let ai = self.ai.clone();
        let mut prompt = self.clone();
        let mut problem = String::new();
        for _ in 0..2 {
            let answer = match prompt.run(Some(schema.clone()), &mut |_: &str| {}).await {
                Err(AiError::Invalid(reason)) => {
                    // There is nothing to mend, so the same is asked again.
                    problem = reason;
                    prompt = self.clone();
                    continue;
                }
                answer => answer?,
            };
            if answer.stop == Stop::Length {
                return Err(AiError::TooLong);
            }
            problem = match serde_json::from_str::<T>(&answer.text) {
                Ok(value) => match value.validate() {
                    Ok(()) => return Ok(value),
                    Err(errors) => {
                        let lines = errors.0.iter();
                        let line = lines.map(|one| format!("{}: {}", one.field, one.message));
                        line.collect::<Vec<_>>().join("\n")
                    }
                },
                Err(error) => error.to_string(),
            };
            let text = format!("That is not valid. Answer again, and mend this:\n{problem}");
            prompt = Prompt {
                model: self.model.clone(),
                effort: self.effort.clone(),
                max_tokens: self.max_tokens,
                #[cfg(feature = "tools")]
                tools: self.tools.clone(),
                #[cfg(feature = "tools")]
                allowed: self.allowed.clone(),
                ..ai.prompt(text).after(answer.conversation)
            };
        }
        Err(AiError::Invalid(problem))
    }

    /// Asks, and gives the text while it is written. It can be read after the
    /// route has returned: the tools still run as the user of the request.
    pub fn stream(self) -> AiStream {
        let (sender, parts) = mpsc::unbounded_channel();
        let work = async move {
            let mut send = |part: &str| {
                let _ = sender.send(part.to_owned());
            };
            self.run(None, &mut send).await
        };
        AiStream {
            work: Some(scafra::request::carried(work)),
            parts,
            answer: None,
        }
    }

    /// What the model can call now.
    #[cfg(feature = "tools")]
    fn offered(&self) -> Vec<ToolDescription> {
        let Some(tools) = &self.tools else {
            return Vec::new();
        };
        let user = scafra::CurrentUser::current();
        let all = tools.list(user.as_ref());
        let offered = all.into_iter().filter_map(|mut tool| {
            let name = tool["name"].as_str()?.to_owned();
            let is_harmless = tool["annotations"]["readOnlyHint"] == true;
            (is_harmless || self.allowed.contains(&name)).then(|| ToolDescription {
                description: tool["description"].as_str().unwrap_or_default().to_owned(),
                input: tool["inputSchema"].take(),
                name,
            })
        });
        offered.collect()
    }

    #[cfg(not(feature = "tools"))]
    fn offered(&self) -> Vec<ToolDescription> {
        Vec::new()
    }

    async fn call(&self, offered: &[ToolDescription], call: crate::model::ToolCall) -> ToolResult {
        let nothing = |text: String| ToolResult {
            id: call.id.clone(),
            text,
            is_error: true,
        };
        if !offered.iter().any(|tool| tool.name == call.name) {
            return nothing(format!("there is no tool `{}`", call.name));
        }
        #[cfg(feature = "tools")]
        if let Some(tools) = &self.tools {
            if let Some(result) = tools.call(&call.name, call.input).await {
                let text = result["content"][0]["text"].as_str().unwrap_or_default();
                return ToolResult {
                    id: call.id,
                    text: text.to_owned(),
                    is_error: result["isError"] == true,
                };
            }
        }
        nothing(format!("the tool `{}` cannot be called", call.name))
    }

    async fn run(
        &self,
        schema: Option<serde_json::Value>,
        text: &mut dyn Show,
    ) -> Result<Answer, AiError> {
        let settings = &self.ai.0.settings;
        let offered = self.offered();
        let names = offered.iter().map(|tool| tool.name.clone());
        let names = names.collect::<Vec<_>>();
        let mut past = self.past.clone();
        let system = self.system.clone().or_else(|| past.system.clone());
        if past.system != system || past.tools != names {
            forget_thoughts(&mut past.turns);
        }
        let mut request = ModelRequest {
            model: self.model.clone().unwrap_or_else(|| settings.model.clone()),
            system,
            turns: past.turns,
            tools: offered,
            schema,
            max_tokens: self.max_tokens.unwrap_or(settings.max_tokens).max(1),
            effort: self.effort.clone().or_else(|| settings.effort.clone()),
        };
        request.turns.push(Turn::User {
            text: self.text.clone(),
            files: self.files.clone(),
        });
        let mut usage = Usage::default();
        for _ in 0..=settings.max_steps {
            let reply = self.ai.ask(&request, text).await?;
            usage += reply.usage;
            match &reply.stop {
                Stop::Refused(category) => return Err(AiError::Refused(category.clone())),
                Stop::Schema => {
                    return Err(AiError::Invalid(
                        "it did not get the right shape".to_owned(),
                    ))
                }
                _ => {}
            }
            let provider = match &self.ai.0.fake {
                Some(fake) if !fake.is_real() => "test",
                _ => self
                    .ai
                    .0
                    .model
                    .as_ref()
                    .map_or("", |model| model.provider()),
            };
            request.turns.push(Turn::Model {
                text: reply.text.clone(),
                calls: reply.calls.clone(),
                original: reply.original.map(|content| Original {
                    provider: provider.to_owned(),
                    content,
                }),
            });
            if reply.stop != Stop::Tools {
                return Ok(Answer {
                    text: reply.text,
                    stop: reply.stop,
                    usage,
                    conversation: Conversation {
                        system: request.system,
                        tools: names,
                        turns: request.turns,
                    },
                });
            }
            let mut results = Vec::with_capacity(reply.calls.len());
            for call in reply.calls {
                results.push(self.call(&request.tools, call).await);
            }
            request.turns.push(Turn::Tools { results });
        }
        Err(AiError::TooManySteps(settings.max_steps))
    }
}

fn forget_thoughts(turns: &mut [Turn]) {
    for turn in turns {
        if let Turn::Model {
            original: Some(original),
            ..
        } = turn
        {
            if original.provider == anthropic::NAME {
                anthropic::without_thoughts(&mut original.content);
            }
        }
    }
}

type Work = Pin<Box<dyn Future<Output = Result<Answer, AiError>> + Send>>;

/// An answer while it is written. Dropping it stops the model.
pub struct AiStream {
    work: Option<Work>,
    parts: mpsc::UnboundedReceiver<String>,
    answer: Option<Answer>,
}

impl std::fmt::Debug for AiStream {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("AiStream").finish_non_exhaustive()
    }
}

impl AiStream {
    /// The next part of the text, or `None` when everything is there. With
    /// tools, the text before each of them is here too.
    pub async fn next(&mut self) -> Result<Option<String>, AiError> {
        loop {
            if let Ok(part) = self.parts.try_recv() {
                return Ok(Some(part));
            }
            let Some(work) = &mut self.work else {
                return Ok(None);
            };
            tokio::select! {
                biased;
                Some(part) = self.parts.recv() => return Ok(Some(part)),
                answer = work => {
                    self.work = None;
                    // What is still waiting comes first.
                    self.answer = Some(answer?);
                }
            }
        }
    }

    /// The whole answer, after waiting for its end.
    pub async fn answer(mut self) -> Result<Answer, AiError> {
        while self.next().await?.is_some() {}
        self.answer
            .ok_or_else(|| AiError::Interrupted("it was read after a failure".to_owned()))
    }
}
