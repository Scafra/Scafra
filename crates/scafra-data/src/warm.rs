//! Hands a connection from one statement to the next.
//!
//! The pool of SQLx asks the database whether a connection still works each
//! time it is taken and each time it is returned. That is three answers from
//! the database for one query. A connection whose statement has just succeeded
//! works, so here the next statement gets it directly.
//!
//! Every connection is back in the pool after [`KEPT`], which then checks it
//! as usual. So its limits for age and idleness hold, and whoever takes
//! connections from the pool itself gets them too.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use sqlx::{pool::PoolConnection, Pool};
use tokio::{runtime::Handle, sync::oneshot, time::Instant};

use crate::driver::Driver;

/// How long a connection passes from statement to statement.
const KEPT: Duration = Duration::from_millis(20);

/// One of the connections that statements may have at the same time.
struct Place<D: Driver>(Option<Arc<Warm<D>>>);

impl<D: Driver> Drop for Place<D> {
    fn drop(&mut self) {
        if let Some(warm) = self.0.take() {
            warm.leave();
        }
    }
}

/// A connection for one statement. When it is dropped it goes to the pool,
/// which checks it.
pub(crate) struct Passed<D: Driver> {
    pub(crate) connection: PoolConnection<D>,
    since: Instant,
    place: Place<D>,
}

/// What somebody who waits gets: a connection, or the place to ask for one.
enum Turn<D: Driver> {
    Connection(Passed<D>),
    Place(Place<D>),
}

struct Desk<D: Driver> {
    /// Connections that nobody uses. Nobody waits while there is one.
    free: Vec<Passed<D>>,
    waiting: VecDeque<oneshot::Sender<Turn<D>>>,
    /// Places that are taken, also by the free ones.
    taken: u32,
    is_swept: bool,
}

pub(crate) struct Warm<D: Driver> {
    desk: Mutex<Desk<D>>,
    pool: Pool<D>,
}

impl<D: Driver> Warm<D> {
    pub(crate) fn new(pool: Pool<D>) -> Arc<Self> {
        Arc::new(Self {
            desk: Mutex::new(Desk {
                free: Vec::new(),
                waiting: VecDeque::new(),
                taken: 0,
                is_swept: false,
            }),
            pool,
        })
    }

    fn desk(&self) -> MutexGuard<'_, Desk<D>> {
        self.desk.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Connections that the pool counts as used, although they are not.
    pub(crate) fn free(&self) -> usize {
        self.desk().free.len()
    }

    /// The connection of a statement that has just ended, or one from the pool.
    pub(crate) async fn take(self: &Arc<Self>) -> Result<Passed<D>, sqlx::Error> {
        let options = self.pool.options();
        let receiver = {
            let mut desk = self.desk();
            if let Some(passed) = desk.free.pop() {
                return Ok(passed);
            }
            if desk.taken < options.get_max_connections() {
                desk.taken += 1;
                None
            } else {
                let (sender, receiver) = oneshot::channel();
                desk.waiting.push_back(sender);
                Some(receiver)
            }
        };
        let turn = match receiver {
            Some(receiver) => tokio::time::timeout(options.get_acquire_timeout(), receiver)
                .await
                .ok()
                .and_then(Result::ok)
                .ok_or(sqlx::Error::PoolTimedOut)?,
            None => Turn::Place(Place(Some(Arc::clone(self)))),
        };
        match turn {
            Turn::Connection(passed) => Ok(passed),
            Turn::Place(place) => Ok(Passed {
                connection: self.pool.acquire().await?,
                since: Instant::now(),
                place,
            }),
        }
    }

    /// Gives somebody else the place of a connection that is gone.
    fn leave(self: &Arc<Self>) {
        let mut desk = self.desk();
        while let Some(next) = desk.waiting.pop_front() {
            match next.send(Turn::Place(Place(Some(Arc::clone(self))))) {
                Ok(()) => return,
                // It must not come here again when it is dropped.
                Err(Turn::Place(mut refused)) => refused.0 = None,
                Err(Turn::Connection(_)) => {}
            }
        }
        desk.taken = desk.taken.saturating_sub(1);
    }

    /// Returns what was not used again, until there is nothing left.
    async fn sweep(self: Arc<Self>) {
        // Connections must not outlive the runtime when it stops before this.
        let warm = Stop(self);
        loop {
            tokio::time::sleep(KEPT).await;
            let (old, is_done) = {
                let mut desk = warm.0.desk();
                let (old, free) = std::mem::take(&mut desk.free)
                    .into_iter()
                    .partition::<Vec<_>, _>(|passed| passed.since.elapsed() >= KEPT);
                desk.free = free;
                desk.is_swept = !desk.free.is_empty();
                (old, desk.free.is_empty())
            };
            drop(old);
            if is_done {
                return;
            }
        }
    }
}

struct Stop<D: Driver>(Arc<Warm<D>>);

impl<D: Driver> Drop for Stop<D> {
    fn drop(&mut self) {
        let free = {
            let mut desk = self.0.desk();
            if !desk.is_swept {
                return;
            }
            desk.is_swept = false;
            std::mem::take(&mut desk.free)
        };
        // SQLx starts a task for each connection that it gets back.
        if Handle::try_current().is_err() {
            std::mem::forget(free);
        }
    }
}

impl<D: Driver> Passed<D> {
    /// The statement has succeeded, so the next one can have the connection.
    pub(crate) fn works(self) {
        let Some(warm) = self.place.0.clone() else {
            return;
        };
        let Ok(runtime) = Handle::try_current() else {
            return;
        };
        if self.since.elapsed() >= KEPT {
            return;
        }
        let mut desk = warm.desk();
        let mut passed = self;
        while let Some(next) = desk.waiting.pop_front() {
            match next.send(Turn::Connection(passed)) {
                Err(Turn::Connection(refused)) => passed = refused,
                Ok(()) | Err(Turn::Place(_)) => return,
            }
        }
        desk.free.push(passed);
        if !desk.is_swept {
            desk.is_swept = true;
            runtime.spawn(Arc::clone(&warm).sweep());
        }
    }

    /// For work that takes longer than one statement.
    pub(crate) fn into_connection(self) -> PoolConnection<D> {
        self.connection
    }
}
