//! A model that a test makes up.

use std::{
    collections::VecDeque,
    sync::{Mutex, MutexGuard, PoisonError},
};

use scafra::prelude::*;
use serde::Serialize;
use serde_json::Value;

use crate::{
    model::{Show, ToolCall},
    AiError, Embedder, Model, ModelReply, ModelRequest, Stop, Usage,
};

/// Answers for the models in a test. Nothing leaves the process.
///
/// ```ignore
/// let ai = app.shared::<FakeAi>();
/// ai.call("find_order", json!({"number": 7}));
/// ai.answer("It is on its way.");
///
/// app.post("/questions").text("Where is order 7?").await.assert_status(200);
/// assert_eq!(ai.asked()[0].system.as_deref(), Some("Be brief."));
/// ```
///
/// The vectors of a text are made of its words, so texts with the same words are
/// near each other.
#[derive(Clone, Default)]
pub struct FakeAi(Arc<Mutex<Known>>);

#[derive(Default)]
struct Known {
    replies: VecDeque<Result<ModelReply, AiError>>,
    asked: Vec<ModelRequest>,
    real: bool,
}

impl std::fmt::Debug for FakeAi {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("FakeAi").finish_non_exhaustive()
    }
}

impl FakeAi {
    fn lock(&self) -> MutexGuard<'_, Known> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn reply(&self, reply: Result<ModelReply, AiError>) {
        self.lock().replies.push_back(reply);
    }

    /// The next prompt is answered with this text. Prompts are answered in the
    /// order of these calls, each once.
    pub fn answer(&self, text: impl Into<String>) {
        let text = text.into();
        let output = text.split_whitespace().count() as u64;
        self.reply(Ok(ModelReply {
            text,
            usage: Usage {
                output,
                ..Usage::default()
            },
            ..ModelReply::default()
        }));
    }

    /// The next prompt is answered with this value, for `read`.
    ///
    /// # Panics
    ///
    /// When the value cannot be written as JSON.
    pub fn answer_json(&self, value: &impl Serialize) {
        let text = serde_json::to_string(value);
        self.answer(text.unwrap_or_else(|error| panic!("the answer cannot be JSON: {error}")));
    }

    /// The model asks for a tool. The answer after that belongs to the same
    /// prompt.
    pub fn call(&self, tool: impl Into<String>, input: Value) {
        self.reply(Ok(ModelReply {
            calls: vec![ToolCall {
                id: format!("call_{}", self.lock().replies.len() + 1),
                name: tool.into(),
                input,
            }],
            stop: Stop::Tools,
            ..ModelReply::default()
        }));
    }

    /// The model stops for this reason, such as [`Stop::Refused`].
    pub fn stop(&self, stop: Stop) {
        self.reply(Ok(ModelReply {
            stop,
            ..ModelReply::default()
        }));
    }

    /// The next prompt fails. An error that is only for a moment is tried again,
    /// as with a real model.
    pub fn fail(&self, error: AiError) {
        self.reply(Err(error));
    }

    /// What the model got, the oldest first. Every step with tools is one.
    pub fn asked(&self) -> Vec<ModelRequest> {
        self.lock().asked.clone()
    }

    /// Uses the provider of the configuration instead. `FakeHttp` can then
    /// answer in its place, with the clients `ai` and `ai_embeddings`.
    pub fn use_provider(&self) {
        self.lock().real = true;
    }

    pub(crate) fn is_real(&self) -> bool {
        self.lock().real
    }
}

#[async_trait::async_trait]
impl Model for FakeAi {
    fn provider(&self) -> &'static str {
        "test"
    }

    async fn answer(
        &self,
        request: &ModelRequest,
        text: &mut dyn Show,
    ) -> Result<ModelReply, AiError> {
        let reply = {
            let mut known = self.lock();
            known.asked.push(request.clone());
            known.replies.pop_front()
        };
        let reply = reply.ok_or(AiError::NoAnswer)??;
        // In parts, as a real one.
        for word in reply.text.split_inclusive(' ') {
            text.show(word);
        }
        Ok(reply)
    }
}

/// How many numbers a vector has in tests, unless the configuration says it.
const DIMENSIONS: usize = 256;

/// Counts words, for vectors that a test can reckon with.
pub(crate) struct FakeEmbedder(pub(crate) Option<u32>);

#[async_trait::async_trait]
impl Embedder for FakeEmbedder {
    fn model(&self) -> &str {
        "test"
    }

    async fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, AiError> {
        let dimensions = self.0.map_or(DIMENSIONS, |number| number.max(1) as usize);
        let vector = |text: &String| {
            let mut numbers = vec![0.0; dimensions];
            for word in text.split(|letter: char| !letter.is_alphanumeric()) {
                if word.is_empty() {
                    continue;
                }
                let start = 0xcbf2_9ce4_8422_2325_u64;
                let hash = word.to_lowercase().bytes().fold(start, |hash, byte| {
                    (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
                });
                let place = (hash >> 7) % dimensions as u64;
                if let Some(number) = numbers.get_mut(place as usize) {
                    *number += 1.0;
                }
            }
            numbers
        };
        Ok(texts.iter().map(vector).collect())
    }
}
