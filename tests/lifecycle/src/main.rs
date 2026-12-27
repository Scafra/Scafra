use std::{sync::Arc, time::Duration};

use scafra::prelude::*;
use serde::{Deserialize, Serialize};

/// Read by the tests that start the process with wrong values.
#[derive(Debug, Default, Deserialize, Serialize, Config)]
#[config(prefix = "limits")]
pub struct Limits {
    pub attempts: u16,
    pub pause_ms: u64,
}

#[service]
pub struct Work {
    limits: Settings<Limits>,
}

#[get("/")]
async fn index(work: Arc<Work>) -> String {
    work.limits.attempts.to_string()
}

#[get("/slow")]
async fn slow(work: Arc<Work>) -> &'static str {
    tokio::time::sleep(Duration::from_millis(work.limits.pause_ms)).await;
    "finished"
}

/// Hangs in the way the `HANG` variable asks for.
#[on_shutdown]
async fn stop() {
    match std::env::var("HANG").as_deref() {
        Ok("async") => std::future::pending().await,
        Ok("sync") => std::thread::sleep(Duration::from_secs(60)),
        _ => println!("stopped"),
    }
}

#[scafra::main]
async fn main() {}
