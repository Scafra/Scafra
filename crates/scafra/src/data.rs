//! Databases. With `data.url` in the configuration, `Arc<dyn MyRepository>`,
//! `Db` and the pool can be used in any component.

pub use scafra_data::*;

use std::{
    sync::{Mutex, PoisonError},
    time::Duration,
};

use scafra_config::DatabaseConfig;

use crate::{
    __private::GraphContext,
    foundation::{ShutdownPolicy, ShutdownReason},
    AsyncResource,
};

/// The pool made from `data.*`. A provider in the application that returns
/// `PgPool`, or the pool of the database it uses, replaces it.
#[doc(hidden)]
pub async fn default_pool(context: &GraphContext) -> Result<DefaultPool, DataError> {
    let config = &context
        .config()
        .map_err(|_| settings("invalid configuration"))?
        .data;
    let schemas = config.tenants.mode == scafra_config::TenantMode::Schema;
    match connect::<DefaultDriver>(context, "", &config.main(), schemas).await {
        Ok(database) => {
            if !schemas {
                context.runtime().share(OwnPool);
            }
            Ok(database.pool().clone())
        }
        Err(error) => Err(report(error)),
    }
}

/// The pool is not one that the application made, which could change its
/// connections when they are taken.
#[derive(Clone)]
struct OwnPool;

/// The handle used by repositories. Checks or updates the schema first.
#[doc(hidden)]
pub async fn default_db(context: &GraphContext, pool: DefaultPool) -> Result<Db, DataError> {
    let config = context
        .config()
        .map_err(|_| settings("invalid configuration"))?;
    let files = context.migrations();
    if !files.is_empty() {
        let migrations = Migrations::new(files);
        let result = if config.data.migrates_at_startup()
            || crate::launch::asks_for_migrations()
            || context.is_test()
        {
            migrations.run(&pool).await
        } else {
            migrations.require_current(&pool).await
        };
        result.map_err(report)?;
    }
    let main = pool_options(&config.data.main());
    let customer = || scafra_data::Tenant::current().map(|tenant| tenant.name().to_owned());
    context
        .runtime()
        .share(scafra_foundation::current::Customer(customer));
    let mut database = Db::new(pool);
    if context.runtime().get::<OwnPool>().is_some() {
        database = database.with_passed_connections();
    }
    if let Some(url) = &config.data.replica_url {
        let options = PoolOptions {
            schemas: config.data.tenants.mode == scafra_config::TenantMode::Schema,
            ..main.clone()
        };
        let replica = Db::<DefaultDriver>::connect(url.expose(), &options);
        database = database.with_replica(replica.await.map_err(report)?.pool().clone());
    }
    let tenants = &config.data.tenants;
    let limits = PoolOptions {
        max_connections: tenants.max_connections.unwrap_or(main.max_connections),
        min_connections: 0,
        ..main
    };
    let database = crate::tenants::separate(context, tenants, limits, database).map_err(report)?;
    database.observe(context.runtime(), "database");
    crate::reports::migrations(context, &database);
    #[cfg(feature = "security")]
    if context
        .config()
        .is_ok_and(|config| config.security.audit.database)
    {
        context
            .library_table(&database, "scafra_audit", crate::audit::TABLE)
            .await?;
        context
            .runtime()
            .add_report(crate::audit::report(database.clone()));
        let sink = crate::audit::DatabaseAudit(database.clone());
        context
            .runtime()
            .share::<std::sync::Arc<dyn crate::security::AuditSink>>(std::sync::Arc::new(sink));
    }
    Ok(database)
}

#[cfg(any(debug_assertions, feature = "test"))]
async fn find<D: Driver>(
    context: &GraphContext,
    name: &str,
    config: &DatabaseConfig,
) -> Result<Option<String>, DataError> {
    crate::dev_data::find::<D>(context, name, config)
        .await
        .map_err(|reason| {
            // It names programs and containers, and no address with a password.
            eprintln!("{reason}");
            settings("no database could be started for development")
        })
}

#[cfg(not(any(debug_assertions, feature = "test")))]
async fn find<D: Driver>(
    _context: &GraphContext,
    _name: &str,
    _config: &DatabaseConfig,
) -> Result<Option<String>, DataError> {
    Ok(None)
}

async fn connect<D: Driver>(
    context: &GraphContext,
    name: &str,
    config: &DatabaseConfig,
    schemas: bool,
) -> Result<Db<D>, DataError> {
    let found = find::<D>(context, name, config).await?;
    let url = match (&found, &config.url) {
        (Some(url), _) => url,
        (None, Some(url)) => url.expose(),
        (None, None) => {
            let (key, variable) = if name.is_empty() {
                ("data.url".to_owned(), "SCAFRA_DATA_URL".to_owned())
            } else {
                (
                    format!("data.databases.{name}.url"),
                    format!("SCAFRA_DATA__DATABASES__{}__URL", name.to_uppercase()),
                )
            };
            return Err(DataError::Unavailable(sqlx::Error::Configuration(
                format!("set `{key}`, for example with the environment variable {variable}").into(),
            )));
        }
    };
    let options = PoolOptions {
        schemas,
        ..pool_options(config)
    };
    Db::connect(url, &options).await
}

fn pool_options(config: &DatabaseConfig) -> PoolOptions {
    PoolOptions {
        max_connections: config.max_connections,
        min_connections: config.min_connections,
        acquire_timeout: Duration::from_secs(config.acquire_timeout_seconds),
        idle_timeout: Duration::from_secs(config.idle_timeout_seconds),
        max_lifetime: Duration::from_secs(config.max_lifetime_seconds),
        ..PoolOptions::default()
    }
}

/// The further databases in `data.databases`.
///
/// Give each one a qualifier, so the compiler can tell them apart:
///
/// ```ignore
/// pub struct Reporting;
///
/// #[provides]
/// #[qualifier(Reporting)]
/// pub async fn reporting(databases: Databases) -> Result<Db, DataError> {
///     databases.open("reporting").await
/// }
///
/// #[repository]
/// #[qualifier(Reporting)]
/// pub trait Reports { /* uses the reporting database */ }
/// ```
///
/// They have their own readiness check and measurements, and close with the
/// application.
#[derive(Clone)]
pub struct Databases {
    context: GraphContext,
    opened: std::sync::Arc<Mutex<Vec<Close>>>,
}

type Close = Box<dyn FnOnce(ShutdownPolicy) -> crate::core::HookFuture + Send>;

#[doc(hidden)]
pub async fn default_databases(context: &GraphContext) -> Databases {
    Databases {
        context: context.clone(),
        opened: std::sync::Arc::default(),
    }
}

impl Databases {
    /// Connects to `data.databases.<name>`.
    pub async fn open<D: Driver>(&self, name: &str) -> Result<Db<D>, DataError> {
        let config = &self
            .context
            .config()
            .map_err(|_| settings("invalid configuration"))?
            .data;
        let database = config.databases.get(name).cloned().unwrap_or_default();
        let database = connect::<D>(&self.context, name, &database, false)
            .await
            .map_err(report)?;
        database.observe(self.context.runtime(), &format!("database-{name}"));
        let closing = database.clone();
        self.opened
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Box::new(move |policy| {
                Box::pin(async move {
                    let _ = closing
                        .shutdown(ShutdownReason::ApplicationRequest, policy)
                        .await;
                    Ok(())
                })
            }));
        Ok(database)
    }

    /// Like [`Databases::open`], and also updates or checks the schema in the
    /// same way as for the main database. Use `scafra::migrations!`.
    pub async fn open_with<D: Driver>(
        &self,
        name: &str,
        migrations: &Migrations,
    ) -> Result<Db<D>, DataError>
    where
        i64: sqlx::Type<D> + for<'r> sqlx::Decode<'r, D>,
        Vec<u8>: sqlx::Type<D> + for<'r> sqlx::Decode<'r, D>,
    {
        let database = self.open::<D>(name).await?;
        let config = self
            .context
            .config()
            .map_err(|_| settings("invalid configuration"))?;
        let result = if config.data.migrates_at_startup()
            || crate::launch::asks_for_migrations()
            || self.context.is_test()
        {
            migrations.run(database.pool()).await
        } else {
            migrations.require_current(database.pool()).await
        };
        result.map_err(report)?;
        Ok(database)
    }
}

impl AsyncResource for Databases {
    type ShutdownError = std::convert::Infallible;

    async fn shutdown(
        &self,
        _reason: ShutdownReason,
        policy: ShutdownPolicy,
    ) -> Result<(), Self::ShutdownError> {
        let opened =
            std::mem::take(&mut *self.opened.lock().unwrap_or_else(PoisonError::into_inner));
        for close in opened {
            let _ = close(policy).await;
        }
        Ok(())
    }
}

fn settings(message: &'static str) -> DataError {
    DataError::Unavailable(sqlx::Error::Configuration(message.into()))
}

/// Startup errors of components are not printed, because they can hold
/// secrets. These are known not to: the address of the database is never part
/// of them.
pub(crate) fn report(error: DataError) -> DataError {
    let cause = std::error::Error::source(&error)
        .map(ToString::to_string)
        .unwrap_or_default();
    tracing::error!(%error, cause, code = error.code(), "the database is not ready");
    error
}
