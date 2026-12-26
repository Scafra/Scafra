//! What a model is asked, and what it answers.

use base64::Engine as _;
use scafra::prelude::*;
use scafra_client::ClientError;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Gets the parts of a text while it is written.
pub trait Show: Send {
    /// One part, which is never empty.
    fn show(&mut self, part: &str);
}

impl<F: FnMut(&str) + Send> Show for F {
    fn show(&mut self, part: &str) {
        self(part);
    }
}

/// Something that answers a prompt. Provide `Arc<dyn Model>` for a provider that
/// this library does not know.
#[async_trait::async_trait]
pub trait Model: Send + Sync {
    /// The name of the provider, such as `anthropic`.
    fn provider(&self) -> &'static str;

    /// Answers once. `text` gets each part of the text as soon as it is there.
    /// Calls that failed are tried again by the caller, so do not do it here.
    async fn answer(
        &self,
        request: &ModelRequest,
        text: &mut dyn Show,
    ) -> Result<ModelReply, AiError>;
}

/// Something that turns texts into vectors. Provide `Arc<dyn Embedder>` for a
/// provider that this library does not know.
#[async_trait::async_trait]
pub trait Embedder: Send + Sync {
    /// The name of the model. Vectors of different models cannot be compared.
    fn model(&self) -> &str;

    /// One vector for each text, in the same order.
    async fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, AiError>;
}

/// Everything that a model gets.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct ModelRequest {
    /// The model, by its name at the provider.
    pub model: String,
    /// What the application tells the model about its task.
    pub system: Option<String>,
    /// What was said, the oldest first.
    pub turns: Vec<Turn>,
    /// What the model can call.
    pub tools: Vec<ToolDescription>,
    /// The schema of the answer, when it is a value.
    pub schema: Option<Value>,
    /// The limit of the answer.
    pub max_tokens: u32,
    /// How much to think.
    pub effort: Option<String>,
}

/// One part of a conversation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "by")]
#[non_exhaustive]
pub enum Turn {
    /// The person, or the application for them.
    User {
        /// What they say.
        text: String,
        /// Pictures and PDF files.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        files: Vec<File>,
    },
    /// The model.
    Model {
        /// What it said.
        text: String,
        /// The tools that it asked for.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        calls: Vec<ToolCall>,
        /// The answer in the words of the provider, for the same provider.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        original: Option<Original>,
    },
    /// What the tools answered.
    Tools {
        /// One for each call.
        results: Vec<ToolResult>,
    },
}

/// An answer as the provider wrote it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Original {
    /// The name of the provider.
    pub provider: String,
    /// What it sent.
    pub content: Value,
}

/// A picture or a PDF file for a model to look at.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct File {
    /// Such as `image/png` or `application/pdf`.
    pub media_type: String,
    /// The bytes, as Base64.
    pub data: String,
}

impl File {
    /// `media_type` is such as `image/png` or `application/pdf`.
    pub fn new(media_type: impl Into<String>, bytes: &[u8]) -> Self {
        Self {
            media_type: media_type.into(),
            data: base64::engine::general_purpose::STANDARD.encode(bytes),
        }
    }

    pub(crate) fn is_picture(&self) -> bool {
        self.media_type.starts_with("image/")
    }
}

impl std::fmt::Debug for File {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("File")
            .field("media_type", &self.media_type)
            .finish_non_exhaustive()
    }
}

/// A function that a model can call.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolDescription {
    /// The name.
    pub name: String,
    /// What it is for.
    pub description: String,
    /// The schema of what it takes.
    pub input: Value,
}

/// A model asks for a function.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    /// Chosen by the provider, to find the result again.
    pub id: String,
    /// The name of the function.
    pub name: String,
    /// What it gets. Never trust it more than the body of a request.
    pub input: Value,
}

/// What a function answered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolResult {
    /// The id of the call.
    pub id: String,
    /// The answer.
    pub text: String,
    /// Whether it failed.
    pub is_error: bool,
}

/// One answer of a model.
#[derive(Debug, Clone, Default)]
pub struct ModelReply {
    /// The text.
    pub text: String,
    /// The tools that it wants.
    pub calls: Vec<ToolCall>,
    /// Why it stopped.
    pub stop: Stop,
    /// What it cost.
    pub usage: Usage,
    /// The answer in the words of the provider. The next request of the
    /// conversation has it.
    pub original: Option<Value>,
}

/// Why an answer ended.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Stop {
    /// The model has said everything.
    #[default]
    End,
    /// It waits for tools.
    Tools,
    /// The answer reached `max_tokens`, so its end is missing.
    Length,
    /// The model or its provider declines. The text is the category, if known.
    Refused(Option<String>),
    /// The answer did not get the shape of the schema.
    Schema,
    /// Something that this library does not know.
    Other(String),
}

/// How many tokens were used.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Usage {
    /// Tokens that the model read, without those from the cache.
    pub input: u64,
    /// Tokens that the provider remembered, which cost less.
    pub cached: u64,
    /// Tokens that it wrote, thoughts included.
    pub output: u64,
}

impl std::ops::AddAssign for Usage {
    fn add_assign(&mut self, other: Self) {
        self.input += other.input;
        self.cached += other.cached;
        self.output += other.output;
    }
}

/// Why there is no answer. The texts have nothing of the prompt.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum AiError {
    /// The provider failed or cannot be reached.
    #[error("the language model failed: {0}")]
    Client(#[from] ClientError),
    /// The provider stopped in the middle of an answer.
    #[error("the language model stopped in the middle of its answer: {0}")]
    Interrupted(String),
    /// The answer took longer than `ai.timeout_ms`.
    #[error("the language model did not finish in time")]
    Timeout,
    /// The model or its provider declines to answer.
    #[error("the language model declined to answer{}", .0.as_ref().map_or_else(String::new, |category| format!(" ({category})")))]
    Refused(Option<String>),
    /// The answer reached `max_tokens`, so the value has no end.
    #[error("the answer of the language model was longer than `max_tokens` allows")]
    TooLong,
    /// The answer is not a valid value, also after another try.
    #[error("the answer of the language model is not valid: {0}")]
    Invalid(String),
    /// The model asked for tools more often than `ai.max_steps`.
    #[error("the language model asked for tools more than {0} times")]
    TooManySteps(u32),
    /// The type or the configuration is wrong.
    #[error("{0}")]
    Setup(String),
    /// Nothing was said about this call in a test.
    #[error("the test has no answer for this prompt; write `app.shared::<FakeAi>().answer(...)`")]
    NoAnswer,
    /// The database failed.
    #[cfg(feature = "documents")]
    #[error(transparent)]
    Data(#[from] scafra::DataError),
}

impl AiError {
    pub(crate) fn is_temporary(&self) -> bool {
        match self {
            Self::Client(ClientError::Refused(refusal)) => {
                // The limit for the month does not go away by waiting.
                let body = serde_json::from_slice::<Value>(&refusal.body).unwrap_or_default();
                let code = &body["error"]["details"]["error_code"];
                let is_spent = *code == "enforced_spend_limit_reached"
                    || body["error"]["code"] == "insufficient_quota";
                !is_spent && matches!(refusal.status, 408 | 409 | 429 | 500 | 502..=504 | 529)
            }
            Self::Client(ClientError::Network { .. }) | Self::Interrupted(_) => true,
            _ => false,
        }
    }
}

/// For an answer that is sent while it is written.
impl From<AiError> for scafra::web::SocketError {
    fn from(error: AiError) -> Self {
        Self::Other(Box::new(error))
    }
}

impl From<AiError> for AppError {
    fn from(error: AiError) -> Self {
        let (status, code) = match error {
            AiError::Refused(_) => (422, "ai_declined"),
            AiError::Timeout => (504, "ai_unavailable"),
            AiError::Client(ClientError::Refused(ref refusal)) if refusal.status == 429 => {
                (503, "ai_unavailable")
            }
            AiError::Client(ClientError::NoAnswer(_) | ClientError::Settings { .. })
            | AiError::Setup(_)
            | AiError::NoAnswer => return Self::internal(error),
            AiError::Client(error) => return error.into(),
            #[cfg(feature = "documents")]
            AiError::Data(error) => return error.into(),
            _ => (502, "ai_failed"),
        };
        tracing::error!(%error, "a language model gave no answer");
        Self::Problem(Problem::new(status, code))
    }
}
