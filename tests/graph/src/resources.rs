use std::{convert::Infallible, sync::Mutex, time::Duration};

use scafra::prelude::*;

tokio::task_local! {
    /// Resources that were closed. The queue is down while it is set.
    pub static CLOSED: Mutex<Vec<&'static str>>;
}

fn close(name: &'static str) {
    let _ = CLOSED.try_with(|closed| closed.lock().unwrap().push(name));
}

pub struct Search;
pub struct Queue;

/// Two resources that each take a while and do not need each other.
#[provides]
pub async fn search() -> Search {
    tokio::time::sleep(Duration::from_millis(200)).await;
    Search
}

#[provides]
pub async fn queue() -> std::result::Result<Queue, std::io::Error> {
    tokio::time::sleep(Duration::from_millis(200)).await;
    if CLOSED.try_with(|_| ()).is_ok() {
        return Err(std::io::Error::other("the queue is down"));
    }
    Ok(Queue)
}

impl AsyncResource for Search {
    type ShutdownError = Infallible;
    async fn shutdown(
        &self,
        _: ShutdownReason,
        _: ShutdownPolicy,
    ) -> std::result::Result<(), Infallible> {
        close("search");
        Ok(())
    }
}
impl AsyncResource for Queue {
    type ShutdownError = Infallible;
    async fn shutdown(
        &self,
        _: ShutdownReason,
        _: ShutdownPolicy,
    ) -> std::result::Result<(), Infallible> {
        close("queue");
        Ok(())
    }
}
