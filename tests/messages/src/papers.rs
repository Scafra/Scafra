//! Work that takes long, and must be done also when the process stops.

use scafra::{jobs::QueueOptions, prelude::*};
use serde::{Deserialize, Serialize};

use crate::warehouse::Seen;

#[derive(Debug, Serialize, Deserialize)]
pub struct Print {
    pub paper: String,
    pub wait_seconds: u64,
}

#[job(retries = 1, timeout = "200ms")]
async fn print(work: &Print, seen: Arc<Seen>) -> Result<(), String> {
    seen.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    match work.paper.as_str() {
        "torn" => Err("the paper is torn".to_owned()),
        "endless" => std::future::pending().await,
        _ => Ok(()),
    }
}

#[post("/print")]
async fn add(queue: JobQueue, work: Json<Print>) -> Result<String> {
    let wait = std::time::Duration::from_secs(work.wait_seconds);
    let options = QueueOptions::new().delay(wait);
    Ok(queue.add_with(&work.0, options).await?.to_string())
}
