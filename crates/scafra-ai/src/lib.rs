//! Language models for Scafra applications: Claude, OpenAI, and every server
//! that speaks like OpenAI, such as Ollama, vLLM and Azure.
//!
//! ```yaml
//! ai:
//!   provider: anthropic
//!   model: claude-opus-5-6
//!   effort: medium
//!   refusal_fallback: true
//!   # api_key: SCAFRA_AI_API_KEY
//! ```
//!
//! ```ignore
//! #[post("/reviews/{id}/summary")]
//! #[roles("staff")]
//! #[limits(rate = "20/1m")]
//! async fn summary(id: i64, ai: Ai, reviews: Arc<dyn Reviews>) -> Result<String> {
//!     let review = reviews.get(&id).await?;
//!     let answer = ai
//!         .prompt(&review.text)
//!         .system("Sum the review up in one sentence.")
//!         .send()
//!         .await?;
//!     Ok(answer.text)
//! }
//! ```
//!
//! # A value instead of a text
//!
//! ```ignore
//! /// What a review says.
//! #[derive(Deserialize, Schema, Validate)]
//! pub struct Opinion {
//!     /// 1 is angry and 5 is happy.
//!     #[validate(range(min = 1, max = 5))]
//!     pub mood: u8,
//!     /// The parts of the product that it names.
//!     pub parts: Vec<String>,
//! }
//!
//! let opinion: Opinion = ai.prompt(&review.text).read().await?;
//! ```
//!
//! The model gets the schema with your comments. The value is checked like the
//! body of a route, and the model gets one more try when it breaks a rule.
//!
//! # While it is written
//!
//! ```ignore
//! let mut stream = ai.prompt(question).stream();
//! while let Some(text) = stream.next().await? {
//!     sender.send(text).await?;
//! }
//! let answer = stream.answer().await?;
//! ```
//!
//! # Conversations
//!
//! [`Answer::conversation`] has everything that was said. Save it, and go on
//! with `ai.prompt("And in winter?").after(conversation)`. Only ever add to it:
//! some models refuse a conversation whose past was changed.
//!
//! # Your own functions
//!
//! With the feature `tools`, a model can call functions with `#[tool]` from
//! `scafra-mcp`:
//!
//! ```ignore
//! let answer = ai.prompt(question).tools(&tools).allow("cancel_order").send().await?;
//! ```
//!
//! - `tools` offers those with `read_only`, and `allow` one that changes
//!   something. A model can be misled by what it reads, so leave `allow` out
//!   when text from strangers is in the prompt.
//! - They run as the user of the request. Roles, scopes and `#[authorize(...)]`
//!   decide as in a route, and a tool that the user may not call is not offered.
//! - `mcp.enabled: false` keeps agents outside from calling them.
//!
//! # Documents
//!
//! With the feature `documents`, `Documents` keeps texts in the main database
//! and finds them by what they mean:
//!
//! ```ignore
//! documents.put("handbook", "holidays", &text).await?;
//!
//! let found = documents.search("handbook", question, 5).await?;
//! let answer = ai.prompt(question).documents(&found).send().await?;
//! ```
//!
//! For your own tables, [`Ai::embed`] makes the values of a column of the type
//! `scafra::data::Vector`.
//!
//! # What it takes care of
//!
//! - Every call has a limit: for the next part of the answer, for the whole
//!   answer, for the length and for the number of steps with tools.
//! - A call that failed for a moment is tried again, as long as nothing has been
//!   shown. `Retry-After` is respected.
//! - Prompts and answers are never written to the log. Traces and metrics have
//!   the model, the time and the number of tokens, with the names of
//!   OpenTelemetry (`gen_ai.*`).
//! - In `#[scafra::test]` no model is called. [`FakeAi`] answers, and remembers
//!   what was asked.
//!
//! | Setting | Meaning | Default |
//! |---|---|---|
//! | `provider` | `anthropic`, `openai` or `compatible` | `anthropic` |
//! | `model` | the model, by its name at the provider | |
//! | `api_key` | the key, best as `SCAFRA_AI_API_KEY` | |
//! | `url` | another address; needed for `compatible` | that of the provider |
//! | `allow_http` | sends the key without encryption in production | `false` |
//! | `max_tokens` | how long an answer can be, thoughts included | 16000 |
//! | `effort` | how much a model thinks: `low`, `medium`, `high` … | that of the model |
//! | `refusal_fallback` | another Claude answers when the model declines; the newest Opus, Sonnet and Fable have it | `false` |
//! | `part_timeout_ms` | how long to wait for the next part of an answer | 120000 |
//! | `timeout_ms` | how long one answer may take | 600000 |
//! | `retries` | how often a call that failed for a moment is tried again | 2 |
//! | `max_steps` | how often a model can ask for tools in one prompt | 10 |
//! | `concurrency` | calls at the same time; 0 has no limit | 50 |
//! | `embeddings.url`, `.api_key`, `.model`, `.dimensions` | a server with `/embeddings` as OpenAI has it | |
//! | `embeddings.batch` | texts in one call | 100 |
//! | `documents.pgvector` | searches in PostgreSQL with its extension `vector` | `false` |
//! | `documents.part_size` | how many characters a part of a document has | 1500 |
//!
//! Provide `Arc<dyn Model>` or `Arc<dyn Embedder>` to use something else.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod anthropic;
#[cfg(feature = "documents")]
pub mod documents;
mod events;
mod fake;
pub mod model;
mod openai;
pub mod prompt;
mod schema;
pub mod settings;

#[cfg(feature = "documents")]
pub use documents::{Documents, Found};
pub use fake::FakeAi;
pub use model::{AiError, Embedder, File, Model, ModelReply, ModelRequest, Stop, Usage};
pub use prompt::{Ai, AiStream, Answer, Conversation, Prompt};
pub use settings::{AiSettings, DocumentsSettings, EmbeddingsSettings, Provider};

use scafra::{extension::Extension, prelude::*};
use scafra_client::Clients;

/// Used unless the application provides its own.
#[provides(default)]
pub fn ai(
    settings: Settings<AiSettings>,
    model: Option<Arc<dyn Model>>,
    embedder: Option<Arc<dyn Embedder>>,
    extension: Extension,
) -> Result<Ai, AiError> {
    let clients = Clients::for_library(&extension);
    Ai::for_application(&settings, model, embedder, &clients, &extension)
}

scafra::module!();
