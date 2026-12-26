//! The transaction that belongs to the running task.

use std::{
    any::Any,
    future::Future,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex as StdMutex, PoisonError,
    },
};

use sqlx::{Pool, Transaction};
use tokio::sync::{Mutex, OwnedMutexGuard};

use crate::{
    db::same_pool,
    driver::{trusted, BoxFuture, DefaultDriver, Driver},
    tenant::Tenant,
    transaction::{Access, TransactionOptions},
    DataError, Db,
};

tokio::task_local! {
    static CURRENT: Arc<Unit>;
}

type Callback = BoxFuture<'static, ()>;

/// The transaction starts with the first query, so a method that never uses
/// the database does not hold a connection.
#[derive(Default)]
pub(crate) struct Unit {
    options: TransactionOptions,
    state: Arc<Mutex<State>>,
    failed: AtomicBool,
    /// The application ran its own queries, which can have failed unseen.
    external: AtomicBool,
    /// Work for after the commit.
    callbacks: StdMutex<Vec<Callback>>,
}

#[derive(Default)]
struct State {
    active: Option<Active>,
    /// Nested parts that are running. They are `true` when the database knows
    /// the savepoint, which it does from the first query in the part.
    savepoints: Vec<bool>,
}

struct Active {
    /// A `Pool<D>`.
    pool: Box<dyn Any + Send>,
    /// Whose rows it can see.
    tenant: Option<Tenant>,
    transaction: Box<dyn AnyTransaction>,
}

/// A transaction of any database, so the unit does not have to be generic.
trait AnyTransaction: Send {
    fn as_any(&self) -> &dyn Any;
    fn as_any_mut(&mut self) -> &mut dyn Any;
    fn run(&mut self, sql: String) -> BoxFuture<'_, Result<(), sqlx::Error>>;
    fn commit(self: Box<Self>) -> BoxFuture<'static, Result<(), sqlx::Error>>;
    fn rollback(self: Box<Self>) -> BoxFuture<'static, Result<(), sqlx::Error>>;
}

impl<D: Driver> AnyTransaction for Transaction<'static, D> {
    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn run(&mut self, sql: String) -> BoxFuture<'_, Result<(), sqlx::Error>> {
        D::batch(self, trusted(sql))
    }

    fn commit(self: Box<Self>) -> BoxFuture<'static, Result<(), sqlx::Error>> {
        Box::pin((*self).commit())
    }

    fn rollback(self: Box<Self>) -> BoxFuture<'static, Result<(), sqlx::Error>> {
        Box::pin((*self).rollback())
    }
}

pub(crate) struct UnitGuard<D: Driver> {
    state: OwnedMutexGuard<State>,
    driver: std::marker::PhantomData<fn() -> D>,
}

const STARTED: &str = "a unit guard is only made for a started transaction";

impl<D: Driver> UnitGuard<D> {
    pub(crate) fn connection(&self) -> &D::Connection {
        self.state
            .active
            .as_ref()
            .and_then(|active| {
                active
                    .transaction
                    .as_any()
                    .downcast_ref::<Transaction<'static, D>>()
            })
            .expect(STARTED)
    }

    pub(crate) fn connection_mut(&mut self) -> &mut D::Connection {
        self.state
            .active
            .as_mut()
            .and_then(|active| {
                active
                    .transaction
                    .as_any_mut()
                    .downcast_mut::<Transaction<'static, D>>()
            })
            .expect(STARTED)
    }
}

pub(crate) fn current_unit() -> Option<Arc<Unit>> {
    CURRENT.try_with(Arc::clone).ok()
}

fn savepoint(index: usize) -> String {
    format!("scafra_{index}")
}

impl Unit {
    fn new(options: TransactionOptions) -> Self {
        Self {
            options,
            ..Self::default()
        }
    }

    pub(crate) fn mark_failed(&self) {
        self.failed.store(true, Ordering::Release);
    }

    pub(crate) fn mark_external(&self) {
        self.external.store(true, Ordering::Release);
    }

    pub(crate) async fn lease<D: Driver>(
        &self,
        database: &Db<D>,
    ) -> Result<UnitGuard<D>, DataError> {
        let mut state = Arc::clone(&self.state).lock_owned().await;
        let tenant = database.tenant();
        match &state.active {
            Some(active)
                if !active
                    .pool
                    .downcast_ref::<Pool<D>>()
                    .is_some_and(|pool| same_pool(pool, database.pool()))
                    || active.tenant != tenant =>
            {
                return Err(DataError::SeveralDatabases);
            }
            Some(_) => {}
            None => {
                let read_only = self.options.access == Access::ReadOnly;
                let connection = database.connection(tenant.as_ref(), read_only).await?;
                state.active = Some(Active {
                    pool: Box::new(database.pool().clone()),
                    tenant,
                    transaction: Box::new(D::begin(connection, self.options).await?),
                });
            }
        }
        let State { active, savepoints } = &mut *state;
        if let Some(active) = active {
            for (index, known) in savepoints
                .iter_mut()
                .enumerate()
                .filter(|(_, known)| !**known)
            {
                let sql = format!("savepoint {}", savepoint(index));
                active.transaction.run(sql).await?;
                *known = true;
            }
        }
        Ok(UnitGuard {
            state,
            driver: std::marker::PhantomData,
        })
    }

    async fn commit(&self) -> Result<(), DataError> {
        if self.failed.load(Ordering::Acquire) {
            self.rollback().await;
            return Err(DataError::RolledBack);
        }
        let active = self.state.lock().await.active.take();
        if let Some(mut active) = active {
            if self.external.load(Ordering::Acquire)
                && active.transaction.run("select 1".to_owned()).await.is_err()
            {
                let _ = active.transaction.rollback().await;
                return Err(DataError::RolledBack);
            }
            active.transaction.commit().await?;
        }
        Ok(())
    }

    async fn rollback(&self) {
        let active = self.state.lock().await.active.take();
        if let Some(active) = active {
            // Without an answer the connection is dropped, and the database
            // rolls back by itself.
            let _ = active.transaction.rollback().await;
        }
    }

    fn callbacks(&self) -> std::sync::MutexGuard<'_, Vec<Callback>> {
        self.callbacks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs what waited for the commit, in the order it was added.
    async fn run_callbacks(&self) {
        let callbacks = std::mem::take(&mut *self.callbacks());
        for callback in callbacks {
            callback.await;
        }
    }

    /// Ends the innermost part and returns `false` when the database could not
    /// go back, in which case nothing can be saved any more.
    async fn end_nested(&self, keep: bool) -> bool {
        let mut state = self.state.lock().await;
        let known = state.savepoints.pop().unwrap_or_default();
        let name = savepoint(state.savepoints.len());
        let Some(active) = state.active.as_mut().filter(|_| known) else {
            return true;
        };
        let action = if keep { "release" } else { "rollback to" };
        let ended = active
            .transaction
            .run(format!("{action} savepoint {name}"))
            .await
            .is_ok();
        ended
    }
}

/// Runs a piece of work with one outcome. `#[transactional]` calls this.
///
/// - `Ok` commits.
/// - `Err`, a panic or a cancelled future rolls back.
/// - Work inside other work joins it. When the inner part fails, the outer part
///   cannot commit, also if it ignores the error. Use [`nested`] for a part
///   that may fail.
///
/// Work moved to another task with `tokio::spawn` is not part of it.
pub async fn unit_of_work<T, E, F>(work: F) -> Result<T, E>
where
    F: Future<Output = Result<T, E>>,
    E: From<DataError>,
{
    unit_of_work_with(TransactionOptions::new(), work).await
}

/// Like [`unit_of_work`], with settings.
///
/// Inside other work the settings of the outer part count. A part that asks for
/// a stronger isolation than it can get fails instead of running without it.
pub async fn unit_of_work_with<T, E, F>(options: TransactionOptions, work: F) -> Result<T, E>
where
    F: Future<Output = Result<T, E>>,
    E: From<DataError>,
{
    let work = async {
        match options.timeout {
            Some(limit) => match tokio::time::timeout(limit, work).await {
                Ok(result) => result,
                Err(_) => Err(DataError::TimedOut.into()),
            },
            None => work.await,
        }
    };
    if let Some(outer) = current_unit() {
        if options.isolation > outer.options.isolation {
            outer.mark_failed();
            return Err(DataError::WeakerIsolation.into());
        }
        let result = work.await;
        if result.is_err() {
            outer.mark_failed();
        }
        return result;
    }
    let unit = Arc::new(Unit::new(options));
    match CURRENT.scope(Arc::clone(&unit), work).await {
        Ok(value) => {
            unit.commit().await?;
            unit.run_callbacks().await;
            Ok(value)
        }
        Err(error) => {
            unit.rollback().await;
            Err(error)
        }
    }
}

/// A part of a transaction that can fail on its own. `#[transactional(nested)]`
/// calls this.
///
/// An `Err` undoes what the part did, and the outer work can go on. It uses a
/// savepoint, so run nested parts one after another. Outside a transaction it
/// is the same as [`unit_of_work`].
pub async fn nested<T, E, F>(work: F) -> Result<T, E>
where
    F: Future<Output = Result<T, E>>,
    E: From<DataError>,
{
    let Some(outer) = current_unit() else {
        return unit_of_work(work).await;
    };
    let failed_before = outer.failed.load(Ordering::Acquire);
    let callbacks = outer.callbacks().len();
    outer.state.lock().await.savepoints.push(false);
    // A cancelled or panicking part must not be committed by the outer part.
    let unfinished = MarkFailed(Some(Arc::clone(&outer)));
    let result = work.await;
    unfinished.finished();
    let failed_inside = !failed_before && outer.failed.load(Ordering::Acquire);
    let keep = result.is_ok() && !failed_inside;
    let ended = outer.end_nested(keep).await;
    if !keep {
        outer.callbacks().truncate(callbacks);
        outer
            .failed
            .store(failed_before || !ended, Ordering::Release);
    } else if !ended {
        outer.mark_failed();
    }
    match result {
        Ok(_) if !keep || !ended => Err(DataError::RolledBack.into()),
        result => result,
    }
}

struct MarkFailed(Option<Arc<Unit>>);

impl MarkFailed {
    fn finished(mut self) {
        self.0 = None;
    }
}

impl Drop for MarkFailed {
    fn drop(&mut self) {
        if let Some(unit) = &self.0 {
            unit.mark_failed();
        }
    }
}

/// Runs work when the current transaction has been committed, and never when it
/// is rolled back. Outside a transaction it runs at once.
///
/// The caller of the transaction waits for the work. It starts after the
/// commit, so it cannot change the outcome.
pub async fn after_commit(work: impl Future<Output = ()> + Send + 'static) {
    match current_unit() {
        Some(unit) => unit.callbacks().push(Box::pin(work)),
        None => work.await,
    }
}

/// `true` inside `#[transactional]` or [`Tx::scope`].
pub fn in_transaction() -> bool {
    CURRENT.try_with(|_| ()).is_ok()
}

/// A transaction that you end yourself.
///
/// ```no_run
/// # async fn example(db: scafra_data::Db) -> Result<(), scafra_data::DataError> {
/// let tx = db.begin().await?;
/// tx.scope(async {
///     // Every repository called here uses the transaction.
/// })
/// .await;
/// tx.commit().await
/// # }
/// ```
///
/// Dropping it without [`Tx::commit`] rolls back.
#[must_use = "a transaction is rolled back when it is dropped"]
pub struct Tx<D: Driver = DefaultDriver> {
    unit: Arc<Unit>,
    driver: std::marker::PhantomData<fn() -> D>,
}

impl<D: Driver> Tx<D> {
    pub(crate) async fn begin(
        database: &Db<D>,
        options: TransactionOptions,
    ) -> Result<Self, DataError> {
        let unit = Arc::new(Unit::new(options));
        drop(unit.lease(database).await?);
        Ok(Self {
            unit,
            driver: std::marker::PhantomData,
        })
    }

    /// Runs work inside the transaction. It can be called more than once.
    pub async fn scope<F: Future>(&self, work: F) -> F::Output {
        CURRENT.scope(Arc::clone(&self.unit), work).await
    }

    /// Saves everything.
    pub async fn commit(self) -> Result<(), DataError> {
        self.unit.commit().await?;
        self.unit.run_callbacks().await;
        Ok(())
    }

    /// Forgets everything. Dropping the transaction does the same.
    pub async fn rollback(self) {
        self.unit.rollback().await;
    }
}
