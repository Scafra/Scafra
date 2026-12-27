use std::{
    ops::{Deref, DerefMut},
    sync::{Arc, OnceLock},
    time::Duration,
};

use scafra_foundation::{metrics::Histogram, AppRuntime, ShutdownPolicy, ShutdownReason};
use sqlx::{pool::PoolConnection, Connection, Pool};

use crate::{
    driver::{DefaultDriver, Driver},
    tenant::{Separation, Tenant},
    transaction::TransactionOptions,
    unit::{current_unit, UnitGuard},
    warm::{Passed, Warm},
    DataError, Tx,
};

/// The application's database. Cheap to clone.
///
/// Calls made inside `#[transactional]` use the connection of that
/// transaction. Other calls borrow one from the pool.
///
/// The type names the database only when it is not the one that the features of
/// `scafra` select, as in `Db<Sqlite>`.
pub struct Db<D: Driver = DefaultDriver> {
    pool: Pool<D>,
    /// Passes connections from statement to statement.
    warm: Option<Arc<Warm<D>>>,
    /// How long statements take, when the application measures it.
    durations: Arc<OnceLock<Histogram>>,
    /// A copy for transactions that only read.
    replica: Option<Pool<D>>,
    pub(crate) separation: Option<Separation<D>>,
}

impl<D: Driver> Clone for Db<D> {
    fn clone(&self) -> Self {
        Self {
            pool: self.pool.clone(),
            warm: self.warm.clone(),
            durations: Arc::clone(&self.durations),
            replica: self.replica.clone(),
            separation: self.separation.clone(),
        }
    }
}

impl<D: Driver> std::fmt::Debug for Db<D> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Db")
            .field("database", &D::NAME)
            .field("connections", &self.pool.size())
            .finish_non_exhaustive()
    }
}

/// How the pool is filled.
#[derive(Debug, Clone)]
pub struct PoolOptions {
    /// How many connections there are at most.
    pub max_connections: u32,
    /// How many connections are kept open.
    pub min_connections: u32,
    /// How long to wait for a connection.
    pub acquire_timeout: Duration,
    /// How long a connection may do nothing before it is closed.
    pub idle_timeout: Duration,
    /// How long a connection is used before a new one is made.
    pub max_lifetime: Duration,
    /// What the database calls this application.
    pub application_name: Option<String>,
    /// For [`Db::with_tenant_schemas`].
    pub schemas: bool,
}

impl Default for PoolOptions {
    fn default() -> Self {
        Self {
            max_connections: 10,
            min_connections: 0,
            acquire_timeout: Duration::from_secs(5),
            idle_timeout: Duration::from_secs(600),
            max_lifetime: Duration::from_secs(1800),
            application_name: None,
            schemas: false,
        }
    }
}

impl<D: Driver> Db<D> {
    /// Uses a pool that is there already.
    pub fn new(pool: Pool<D>) -> Self {
        Self {
            pool,
            warm: None,
            durations: Arc::default(),
            replica: None,
            separation: None,
        }
    }

    /// Sends transactions that only read to a copy of the database:
    /// `#[transactional(read_only)]`. A copy is a little behind, so read what
    /// was just written in a transaction that can write.
    pub fn with_replica(mut self, replica: Pool<D>) -> Self {
        self.replica = Some(replica);
        self
    }

    /// A connection whose statement has succeeded goes directly to the next
    /// statement. [`Db::connect`] does this, and it saves two questions to the
    /// database for each statement. Leave it out for a pool of your own that
    /// changes connections when they are taken or returned.
    pub fn with_passed_connections(mut self) -> Self {
        self.warm = Some(Warm::new(self.pool.clone()));
        self
    }

    /// Connects and checks that the database answers.
    pub async fn connect(url: &str, options: &PoolOptions) -> Result<Self, DataError> {
        let database = Self::new(D::connect(url, options).await?);
        Ok(if options.schemas {
            database
        } else {
            database.with_passed_connections()
        })
    }

    /// The pool itself. Queries on it are not part of `#[transactional]`.
    pub fn pool(&self) -> &Pool<D> {
        &self.pool
    }

    /// A connection for your own SQLx queries. It belongs to the current
    /// transaction when there is one.
    pub async fn acquire(&self) -> Result<Lease<D>, DataError> {
        if let Some(unit) = current_unit() {
            unit.mark_external();
        }
        self.lease().await
    }

    pub(crate) async fn lease(&self) -> Result<Lease<D>, DataError> {
        match current_unit() {
            Some(unit) => unit
                .lease(self)
                .await
                .map(|guard| Lease(Source::Unit(guard))),
            None => {
                if let Some(warm) = self.warm() {
                    return Ok(Lease(Source::Passed(warm.take().await?)));
                }
                let connection = self.connection(Tenant::current().as_ref(), false).await?;
                Ok(Lease(Source::Pool(connection)))
            }
        }
    }

    /// `None` when the tenant decides which connection it is.
    fn warm(&self) -> Option<&Arc<Warm<D>>> {
        self.warm.as_ref().filter(|_| self.separation.is_none())
    }

    /// The tenant of the running work, when it decides where the rows are.
    pub(crate) fn tenant(&self) -> Option<Tenant> {
        self.separation.as_ref().and_then(|_| Tenant::current())
    }

    /// A connection to the rows of the tenant, or to what is shared.
    pub(crate) async fn connection(
        &self,
        tenant: Option<&Tenant>,
        read_only: bool,
    ) -> Result<PoolConnection<D>, DataError> {
        let schema = match (&self.separation, tenant) {
            (Some(Separation::Database(pools)), Some(tenant)) => {
                return Ok(pools.of(tenant).await?.acquire().await?);
            }
            (Some(Separation::Schema), Some(tenant)) => Some(tenant.name()),
            _ => None,
        };
        let mut connection = match self.replica.as_ref().filter(|_| read_only) {
            Some(replica) => match replica.acquire().await {
                Ok(connection) => connection,
                Err(error) => {
                    tracing::warn!(%error, "the copy of the database does not answer");
                    self.pool.acquire().await?
                }
            },
            None => match self.warm() {
                Some(warm) => warm.take().await?.into_connection(),
                None => self.pool.acquire().await?,
            },
        };
        if let Some(schema) = schema {
            D::use_schema(&mut connection, schema).await?;
        }
        Ok(connection)
    }

    /// The same database for tables that all tenants share, also when each
    /// tenant has a database of its own.
    pub(crate) async fn lease_shared(&self) -> Result<Lease<D>, DataError> {
        if matches!(self.separation, Some(Separation::Database(_))) {
            return Tenant::without(self.lease()).await;
        }
        self.lease().await
    }

    /// A connection that is not part of the current transaction.
    pub(crate) async fn lease_outside(&self) -> Result<Lease<D>, DataError> {
        Ok(Lease(Source::Pool(self.pool.acquire().await?)))
    }

    /// Starts a transaction that you end yourself.
    pub async fn begin(&self) -> Result<Tx<D>, DataError> {
        self.begin_with(TransactionOptions::new()).await
    }

    /// Begins a transaction with an isolation level, a time limit or read-only.
    pub async fn begin_with(&self, options: TransactionOptions) -> Result<Tx<D>, DataError> {
        Tx::begin(self, options).await
    }

    /// `true` when the database answers a query.
    pub async fn is_healthy(&self) -> bool {
        // The pool itself asks whether the connection works.
        self.pool.acquire().await.is_ok()
    }

    pub(crate) fn durations(&self) -> Option<&Histogram> {
        self.durations.get()
    }

    /// Adds the readiness check and the measurements of the pool.
    pub fn observe(&self, runtime: &AppRuntime, name: &str) {
        let checked = self.clone();
        runtime.add_health_check(name, move || {
            let database = checked.clone();
            async move { database.is_healthy().await }
        });
        let metrics = runtime.metrics();
        let _ = self.durations.set(metrics.histogram(
            "db.client.operation.duration",
            "How long the database takes to answer.",
        ));
        let count = "db.client.connection.count";
        let help = "Database connections by state.";
        let state = |state| {
            [
                ("db.client.connection.pool.name", name),
                ("db.client.connection.state", state),
            ]
        };
        let (pool, warm) = (self.pool.clone(), self.warm.clone());
        let idle = move || (pool.num_idle() + warm.as_ref().map_or(0, |warm| warm.free())) as f64;
        let (pool, free) = (self.pool.clone(), idle.clone());
        metrics.register_gauge(count, help, &state("used"), move || {
            (f64::from(pool.size()) - free()).max(0.0)
        });
        metrics.register_gauge(count, help, &state("idle"), idle);
        if let Some(replica) = &self.replica {
            let replica = replica.clone();
            let labels = [
                ("db.client.connection.pool.name", "replica"),
                ("db.client.connection.state", "used"),
            ];
            metrics.register_gauge(count, help, &labels, move || {
                f64::from(replica.size()) - replica.num_idle() as f64
            });
        }
        let maximum = f64::from(self.pool.options().get_max_connections());
        metrics.register_gauge(
            "db.client.connection.max",
            "Connections that the pool can open.",
            &[("db.client.connection.pool.name", name)],
            move || maximum,
        );
    }
}

impl<D: Driver> scafra_core::AsyncResource for Db<D> {
    type ShutdownError = std::convert::Infallible;

    /// Waits for borrowed connections and closes the pool.
    async fn shutdown(
        &self,
        _reason: ShutdownReason,
        policy: ShutdownPolicy,
    ) -> Result<(), Self::ShutdownError> {
        let close = async {
            self.pool.close().await;
            if let Some(replica) = &self.replica {
                replica.close().await;
            }
            if let Some(Separation::Database(pools)) = &self.separation {
                pools.close().await;
            }
        };
        if tokio::time::timeout(policy.grace_period(), close)
            .await
            .is_err()
        {
            tracing::warn!("database connections were still in use at the shutdown deadline");
        }
        Ok(())
    }
}

/// A borrowed connection. Use `&mut *lease` where SQLx wants an executor.
pub struct Lease<D: Driver = DefaultDriver>(Source<D>);

enum Source<D: Driver> {
    Pool(PoolConnection<D>),
    Passed(Passed<D>),
    Unit(UnitGuard<D>),
}

impl<D: Driver> Deref for Lease<D> {
    type Target = D::Connection;

    fn deref(&self) -> &D::Connection {
        match &self.0 {
            Source::Pool(connection) => connection,
            Source::Passed(passed) => &passed.connection,
            Source::Unit(guard) => guard.connection(),
        }
    }
}

impl<D: Driver> DerefMut for Lease<D> {
    fn deref_mut(&mut self) -> &mut D::Connection {
        match &mut self.0 {
            Source::Pool(connection) => connection,
            Source::Passed(passed) => &mut passed.connection,
            Source::Unit(guard) => guard.connection_mut(),
        }
    }
}

impl<D: Driver> Lease<D> {
    /// Ends the lease after a statement. Without this the pool checks the
    /// connection, as it does when the statement failed or was given up.
    pub(crate) fn end<T>(self, result: &Result<T, sqlx::Error>) {
        if let (Source::Passed(passed), Ok(_)) = (self.0, result) {
            passed.works();
        }
    }
}

/// Two handles are the same database when they share a pool.
pub(crate) fn same_pool<D: Driver>(left: &Pool<D>, right: &Pool<D>) -> bool {
    Arc::<<D::Connection as Connection>::Options>::ptr_eq(
        &left.connect_options(),
        &right.connect_options(),
    )
}
