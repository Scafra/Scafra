//! One calculation for everybody who asks for the same key at the same time.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
};

use tokio::sync::watch;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Progress {
    Running,
    Done,
    Failed,
}

/// The calculations that run now, by key.
#[derive(Default)]
pub(crate) struct Flights(Mutex<HashMap<String, watch::Receiver<Progress>>>);

pub(crate) enum Turn {
    /// This caller calculates, and says how it went.
    Yours(Flight),
    /// Another caller has just stored the value.
    Ready,
    /// The calculation of another caller failed. Everybody tries on their own,
    /// so that nobody waits for one failure after the other.
    Alone,
}

pub(crate) struct Flight {
    flights: Arc<Flights>,
    key: String,
    progress: watch::Sender<Progress>,
}

impl Flight {
    pub(crate) fn finish(self, stored: bool) {
        let outcome = if stored {
            Progress::Done
        } else {
            Progress::Failed
        };
        self.progress.send_replace(outcome);
    }
}

impl Drop for Flight {
    /// Also when the caller stops waiting. The others then see that nobody
    /// calculates any more, and one of them begins.
    fn drop(&mut self) {
        self.flights.lock().remove(&self.key);
    }
}

impl Flights {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, watch::Receiver<Progress>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn join(self: &Arc<Self>, key: &str) -> Result<Flight, watch::Receiver<Progress>> {
        let mut running = self.lock();
        if let Some(progress) = running.get(key) {
            return Err(progress.clone());
        }
        let (progress, receiver) = watch::channel(Progress::Running);
        running.insert(key.to_owned(), receiver);
        Ok(Flight {
            flights: Arc::clone(self),
            key: key.to_owned(),
            progress,
        })
    }

    pub(crate) async fn turn(self: &Arc<Self>, key: &str) -> Turn {
        loop {
            let mut progress = match self.join(key) {
                Ok(flight) => return Turn::Yours(flight),
                Err(progress) => progress,
            };
            let outcome = progress
                .wait_for(|progress| *progress != Progress::Running)
                .await
                .map(|progress| *progress);
            match outcome {
                Ok(Progress::Done) => return Turn::Ready,
                Ok(_) => return Turn::Alone,
                // The caller who calculated went away.
                Err(_) => {}
            }
        }
    }
}
