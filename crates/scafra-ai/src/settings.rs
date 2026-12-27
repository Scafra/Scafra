//! The section `ai` of the configuration.

use std::{collections::BTreeMap, time::Duration};

use scafra::prelude::*;
use scafra_client::ClientSettings;
use serde::{Deserialize, Serialize};

/// Who answers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Provider {
    /// Claude, by Anthropic.
    #[default]
    Anthropic,
    /// OpenAI.
    Openai,
    /// Another server with `/chat/completions`, such as Ollama and vLLM.
    Compatible,
}

/// The section `ai` of the configuration.
#[derive(Debug, Clone, Serialize, Deserialize, Config)]
#[config(prefix = "ai")]
#[serde(default, deny_unknown_fields)]
pub struct AiSettings {
    /// `anthropic`, `openai` or `compatible`.
    pub provider: Provider,
    /// The model, by its name at the provider.
    pub model: String,
    /// The key that the provider gave.
    pub api_key: Option<Secret>,
    /// Another address, such as `http://localhost:11434/v1`.
    pub url: Option<String>,
    /// Sends the key without encryption in production, for a network that is
    /// trusted.
    pub allow_http: bool,
    /// How many tokens an answer can have. What a model thinks counts too.
    pub max_tokens: u32,
    /// How much the model thinks before it answers, in the words of the
    /// provider.
    pub effort: Option<String>,
    /// Lets another Claude answer when the model declines.
    pub refusal_fallback: bool,
    /// How long to wait for the next part of an answer.
    pub part_timeout_ms: u64,
    /// How long one answer may take.
    pub timeout_ms: u64,
    /// How often a call that failed for a moment is tried again.
    pub retries: u32,
    /// How often a model can ask for tools in one prompt.
    pub max_steps: u32,
    /// How many calls can run at the same time. 0 is no limit.
    pub concurrency: usize,
    /// The model that turns texts into vectors.
    pub embeddings: EmbeddingsSettings,
    /// Where documents are kept.
    pub documents: DocumentsSettings,
}

impl Default for AiSettings {
    fn default() -> Self {
        Self {
            provider: Provider::default(),
            model: String::new(),
            api_key: None,
            url: None,
            allow_http: false,
            max_tokens: 16_000,
            effort: None,
            refusal_fallback: false,
            part_timeout_ms: 120_000,
            timeout_ms: 600_000,
            retries: 2,
            max_steps: 10,
            concurrency: 50,
            embeddings: EmbeddingsSettings::default(),
            documents: DocumentsSettings::default(),
        }
    }
}

/// The section `ai.embeddings` of the configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EmbeddingsSettings {
    /// A server with `/embeddings`, such as `https://api.openai.com/v1`.
    pub url: Option<String>,
    /// The key for that server.
    pub api_key: Option<Secret>,
    /// The model, by its name at the server.
    pub model: String,
    /// How many numbers a vector has, for a model that can choose.
    pub dimensions: Option<u32>,
    /// How many texts are sent in one call.
    pub batch: usize,
}

impl Default for EmbeddingsSettings {
    fn default() -> Self {
        Self {
            url: None,
            api_key: None,
            model: String::new(),
            dimensions: None,
            batch: 100,
        }
    }
}

/// The section `ai.documents` of the configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DocumentsSettings {
    /// Searches in PostgreSQL with its extension `vector`, instead of in the
    /// application. It needs `ai.embeddings.dimensions`.
    pub pgvector: bool,
    /// How many characters a part of a document has. A search finds parts.
    pub part_size: usize,
}

impl Default for DocumentsSettings {
    fn default() -> Self {
        Self {
            pgvector: false,
            part_size: 1_500,
        }
    }
}

impl AiSettings {
    pub(crate) fn part_timeout(&self) -> Duration {
        Duration::from_millis(self.part_timeout_ms.max(1))
    }

    /// The connection to a server. `key` is the header that has the key.
    pub(crate) fn connection(&self, url: &str, key: Option<(&str, &Secret)>) -> ClientSettings {
        let mut headers = BTreeMap::new();
        let mut bearer = None;
        match key {
            Some(("authorization", secret)) => bearer = Some(secret.clone()),
            Some((name, secret)) => {
                headers.insert(name.to_owned(), secret.clone());
            }
            None => {}
        }
        ClientSettings {
            url: Some(url.trim_end_matches('/').to_owned()),
            timeout_ms: self.part_timeout_ms.max(1),
            // They are made here, where it is known whether something was shown.
            retries: 0,
            concurrency: self.concurrency,
            headers,
            bearer,
            allow_http: self.allow_http,
            max_answer_bytes: 64 * 1024 * 1024,
            ..ClientSettings::default()
        }
    }
}
