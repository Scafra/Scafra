use std::sync::Arc;

use greeting_kit::Greeter;
use scafra::{on_shutdown, on_start, service};

#[service]
pub struct Jobs {
    greeter: Arc<dyn Greeter>,
}

#[on_start]
async fn prepare(_jobs: Arc<Jobs>) {
    println!("prepared");
}

#[on_shutdown]
async fn clean() {
    println!("cleaned");
}

impl Jobs {
    async fn run(&self) -> Result<(), std::io::Error> {
        println!("{}", self.greeter.greet("worker"));
        match std::env::args().nth(1).as_deref() {
            Some("fail") => Err(std::io::Error::other("failed")),
            Some("wait") => std::future::pending().await,
            _ => Ok(()),
        }
    }
}

/// Uses the same components as a web application would.
#[scafra::main(worker)]
async fn main(jobs: Arc<Jobs>) -> Result<(), std::io::Error> {
    jobs.run().await
}
