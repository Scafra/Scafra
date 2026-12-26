//! Reads server-sent events, in which every provider sends its answer.

use scafra_client::{AnswerParts, ClientError};
use serde_json::Value;

/// The `data` of each event, as JSON.
pub(crate) struct Events {
    parts: AnswerParts,
    /// What has come and is not read yet.
    waiting: Vec<u8>,
    ended: bool,
}

impl Events {
    pub(crate) fn new(parts: AnswerParts) -> Self {
        Self {
            parts,
            waiting: Vec::new(),
            ended: false,
        }
    }

    /// `None` at the end, and after `[DONE]`.
    pub(crate) async fn next(&mut self) -> Result<Option<Value>, ClientError> {
        loop {
            while let Some(line) = self.line() {
                // An event of the providers has one line of data.
                let Some(data) = line.strip_prefix(b"data:") else {
                    continue;
                };
                let data = data.trim_ascii();
                if data == b"[DONE]" {
                    return Ok(None);
                }
                // What is not JSON is nothing that we know.
                if let Ok(value) = serde_json::from_slice(data) {
                    return Ok(Some(value));
                }
            }
            if self.ended {
                return Ok(None);
            }
            match self.parts.next().await? {
                Some(part) => self.waiting.extend_from_slice(&part),
                None => {
                    self.ended = true;
                    self.waiting.push(b'\n');
                }
            }
        }
    }

    fn line(&mut self) -> Option<Vec<u8>> {
        let end = self.waiting.iter().position(|byte| *byte == b'\n')?;
        let mut line = self.waiting.drain(..=end).collect::<Vec<_>>();
        while matches!(line.last(), Some(b'\n' | b'\r')) {
            line.pop();
        }
        Some(line)
    }
}
