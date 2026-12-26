//! What one request did, for the Dev UI. Nothing is kept unless a request runs
//! inside [`follow`].

use std::{
    collections::VecDeque,
    future::Future,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, SystemTime},
};

tokio::task_local! {
    static CURRENT: Option<Activity>;
}

/// Statements that are kept of one request. The rest are only counted.
const MOST: usize = 200;

/// A statement for the database, without its values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Statement {
    /// The statement, without its values.
    pub sql: String,
    /// How long it took.
    pub duration: Duration,
    /// Whether the database refused it.
    pub failed: bool,
}

#[derive(Debug, Default)]
struct Notes {
    statements: Vec<Statement>,
    count: usize,
}

/// Runs work and notes what it does, when there is somewhere to note it.
pub fn follow<F: Future>(activity: Option<Activity>, work: F) -> impl Future<Output = F::Output> {
    CURRENT.scope(activity, work)
}

/// The notes of one request.
#[derive(Debug, Clone, Default)]
pub struct Activity(Arc<Mutex<Notes>>);

impl Activity {
    /// Whether the current work belongs to a request that is followed.
    pub fn is_followed() -> bool {
        CURRENT.try_with(Option::is_some).unwrap_or(false)
    }

    /// Notes a statement of the current request.
    pub fn note(statement: impl FnOnce() -> Statement) {
        let _ = CURRENT.try_with(|activity| {
            let Some(activity) = activity else { return };
            let mut notes = activity.0.lock().unwrap_or_else(PoisonError::into_inner);
            notes.count += 1;
            if notes.statements.len() < MOST {
                notes.statements.push(statement());
            }
        });
    }

    /// How many statements ran, and the first of them.
    pub fn statements(&self) -> (usize, Vec<Statement>) {
        let notes = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        (notes.count, notes.statements.clone())
    }
}

/// A request that was answered.
#[derive(Debug, Clone)]
pub struct Request {
    /// When it arrived.
    pub at: SystemTime,
    /// Such as `GET`.
    pub method: &'static str,
    /// The template of the route, such as `/orders/{id}`.
    pub route: String,
    /// The status of the answer.
    pub status: u16,
    /// How long the answer took.
    pub duration: Duration,
    /// Finds the request in logs and traces.
    pub trace_id: String,
    /// What it did in the database and with other services.
    pub activity: Activity,
}

/// The latest requests. Put it in [`AppRuntime::share`](crate::AppRuntime::share)
/// before the routes are built, and the web server fills it.
#[derive(Debug, Clone, Default)]
pub struct RequestLog(Arc<Mutex<VecDeque<Request>>>);

impl RequestLog {
    const LENGTH: usize = 100;

    /// Keeps a request, and forgets the oldest when there are many.
    pub fn add(&self, request: Request) {
        let mut requests = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if requests.len() == Self::LENGTH {
            requests.pop_front();
        }
        requests.push_back(request);
    }

    /// The latest first.
    pub fn latest(&self) -> Vec<Request> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .rev()
            .cloned()
            .collect()
    }
}
