//! For libraries that connect applications to a service.
//!
//! An extension is an ordinary library with `scafra::module!()`. It offers its
//! client with `#[provides(default)]`, reads its settings with `Settings<T>`,
//! and takes [`Extension`] for the rest: a health check, measurements, and a
//! container for development and tests.
//!
//! ```ignore
//! #[provides(default)]
//! pub async fn cache(
//!     settings: Settings<CacheSettings>,
//!     extension: Extension,
//! ) -> Result<Cache, CacheError> {
//!     let address = match &settings.url {
//!         Some(url) => url.clone(),
//!         None => {
//!             let service = extension
//!                 .dev_service(|| Container::new("cache", "valkey/valkey:8", 6379))
//!                 .await?
//!                 .ok_or(CacheError::NoAddress)?;
//!             format!("127.0.0.1:{}", service.port())
//!         }
//!     };
//!     let cache = Cache::connect(&address).await?;
//!     let checked = cache.clone();
//!     extension.health_check("cache", move || {
//!         let cache = checked.clone();
//!         async move { cache.ping().await.is_ok() }
//!     });
//!     Ok(cache)
//! }
//!
//! scafra::module!();
//! ```
//!
//! The extensions of Scafra itself, such as `scafra-redis`, use nothing else.

use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Weak},
};

pub use scafra_dev::{Container, DevError, Endpoint};
use scafra_foundation::{metrics::Metrics, AppRuntime};

use crate::{__private::GraphContext, launch::is_production};

/// The application that an extension is part of.
#[derive(Clone)]
pub struct Extension(GraphContext);

type Settler = Arc<dyn Fn() -> Pin<Box<dyn Future<Output = bool> + Send>> + Send + Sync>;

/// What `app.settle()` waits for.
#[derive(Clone, Default)]
pub(crate) struct Settlers(pub(crate) Vec<Settler>);

/// The application, for work that is no request. See [`Extension::scope`]. It
/// does not keep the application alive.
#[derive(Clone)]
pub struct Scope(Weak<AppRuntime>);

impl Scope {
    /// Runs work that can find the application.
    pub async fn run<F: Future>(&self, work: F) -> F::Output {
        match self.0.upgrade() {
            Some(application) => scafra_foundation::current::within(application, work).await,
            None => work.await,
        }
    }
}

impl std::fmt::Debug for Extension {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Extension")
            .field("application", &self.application())
            .finish()
    }
}

/// A document about the application that a library writes, for the command
/// `scafra`. It is made without starting the application.
#[doc(hidden)]
pub struct Document {
    pub name: &'static str,
    pub write:
        fn(&Extension, &crate::ConfigLoader) -> Result<serde_json::Value, crate::ConfigError>,
}

inventory::collect!(Document);

pub(crate) fn documents(context: &GraphContext) -> serde_json::Value {
    let extension = Extension(context.clone());
    let documents = inventory::iter::<Document>().map(|document| {
        let written = (document.write)(&extension, context.loader());
        let value = written.unwrap_or_else(|error| serde_json::json!({"error": error.to_string()}));
        (document.name.to_owned(), value)
    });
    serde_json::Value::Object(documents.collect())
}

#[doc(hidden)]
pub async fn default_extension(context: &GraphContext) -> Extension {
    Extension(context.clone())
}

/// Runs work when the current transaction has been committed, and at once when
/// there is none. A transaction that is undone drops it.
pub async fn after_commit(work: impl Future<Output = ()> + Send + 'static) {
    #[cfg(feature = "data")]
    crate::data::after_commit(work).await;
    #[cfg(not(feature = "data"))]
    work.await;
}

/// Whether what is read now can be undone.
pub fn in_transaction() -> bool {
    #[cfg(feature = "data")]
    {
        scafra_data::in_transaction()
    }
    #[cfg(not(feature = "data"))]
    false
}

impl Extension {
    /// The name in `Cargo.toml` of the application.
    pub fn application(&self) -> &'static str {
        self.0.package_name().unwrap_or("app")
    }

    /// The version in `Cargo.toml` of the application.
    pub fn version(&self) -> &'static str {
        self.0.runtime().info().map_or("0.0.0", |info| info.version)
    }

    /// The sections of the configuration that belong to Scafra, such as
    /// `server` and `security`.
    pub fn config(&self) -> Result<&crate::ScafraConfig, crate::ConfigError> {
        self.0.config()
    }

    /// Adds something that people can read, and do, while the application runs.
    /// It is a page in the Dev UI, and an address under `/actuator`.
    pub fn report(&self, report: crate::reports::Report) {
        self.0.runtime().add_report(report);
    }

    /// A report by its name, for a library with pages for the people who run
    /// the application. `None` when nothing has added it.
    pub fn find_report(&self, name: &str) -> Option<crate::reports::Report> {
        self.0.runtime().report(name)
    }

    /// Runs after the functions with `#[on_start]`. An error stops the start.
    pub fn before_start(
        &self,
        name: &'static str,
        work: impl Future<Output = Result<(), crate::core::BoxError>> + Send + 'static,
    ) {
        self.0.before_start(name, Box::pin(work));
    }

    /// Runs after the functions with `#[on_ready]`, when the application does
    /// its work. This is where a library starts to take work from others.
    pub fn when_ready(
        &self,
        name: &'static str,
        work: impl Future<Output = Result<(), crate::core::BoxError>> + Send + 'static,
    ) {
        self.0.when_ready(name, Box::pin(work));
    }

    /// `app.settle()` in a test waits for this too. `wait` answers whether
    /// there was something to wait for.
    pub fn settles_with<F, Fut>(&self, wait: F)
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = bool> + Send + 'static,
    {
        if self.is_test() {
            self.0.runtime().change::<Settlers>(|all| {
                all.0.push(Arc::new(move || Box::pin(wait())));
            });
        }
    }

    /// For work that a library starts by itself. Attributes such as `#[retry]`
    /// and `#[cached]` find the application there.
    pub fn scope(&self) -> Scope {
        Scope(Arc::downgrade(self.0.runtime()))
    }

    /// Whether the application runs in `#[scafra::test]`. Work that leaves the
    /// process, such as sending mail, should be kept and not done.
    pub fn is_test(&self) -> bool {
        self.0.is_test()
    }

    /// Whether the profile is for production, such as `prod` or
    /// `production-eu`.
    pub fn is_production(&self) -> bool {
        is_production(&self.0)
    }

    /// Whether `/ready` would answer `UP`: the application takes requests, and
    /// every health check says yes within two seconds.
    pub async fn is_ready(&self) -> bool {
        const PATIENCE: std::time::Duration = std::time::Duration::from_secs(2);
        let application = self.0.runtime();
        if !application.is_accepting() {
            return false;
        }
        for (_, check) in application.health_checks() {
            if !matches!(tokio::time::timeout(PATIENCE, check()).await, Ok(true)) {
                return false;
            }
        }
        true
    }

    /// Waits by the clock of the application, which a test can move.
    pub async fn sleep(&self, duration: std::time::Duration) {
        self.0.runtime().clock().sleep(duration).await;
    }

    /// Adds a check to `/ready` and `/health`. It is run for each request to
    /// them, and `false` makes the application not ready.
    pub fn health_check<F, Fut>(&self, name: impl Into<String>, check: F)
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = bool> + Send + 'static,
    {
        self.0.runtime().add_health_check(name, check);
    }

    /// Offers something that the framework asks for, such as
    /// `Arc<dyn RateStore>`.
    pub fn share<T: Clone + Send + Sync + 'static>(&self, value: T) {
        self.0.runtime().share(value);
    }

    /// A value that parts of an extension have together. It begins as its
    /// default, and a test finds it with `app.shared()`.
    pub fn shared<T: Clone + Default + Send + Sync + 'static>(&self) -> T {
        let runtime = self.0.runtime();
        runtime.change::<T>(|_| {});
        runtime.get::<T>().unwrap_or_default()
    }

    /// Adds another way to recognise who is calling, besides the header
    /// `Authorization`.
    #[cfg(feature = "security")]
    pub fn authenticate_with(&self, way: impl crate::security::Authenticate + 'static) {
        self.0
            .runtime()
            .change::<crate::security::Authenticators>(|ways| ways.0.push(Arc::new(way)));
    }

    /// Puts something around every route, outside the check of who is calling.
    #[cfg(feature = "web")]
    pub fn around_routes(
        &self,
        layer: impl Fn(axum::Router) -> axum::Router + Send + Sync + 'static,
    ) {
        self.0
            .runtime()
            .change::<crate::web::OuterLayers>(|layers| layers.0.push(Arc::new(layer)));
    }

    /// Makes a table of the library in the main database, when the application
    /// makes its own tables, and fails otherwise if it is missing.
    /// `definition` has statements that every database understands, the first
    /// of which begins with `create table if not exists`.
    #[cfg(feature = "data")]
    pub async fn table<D: crate::data::Driver>(
        &self,
        database: &crate::Db<D>,
        name: &str,
        definition: &str,
    ) -> Result<(), crate::DataError> {
        self.0.library_table(database, name, definition).await
    }

    /// Counters, gauges and histograms on `/metrics`.
    pub fn metrics(&self) -> &Arc<Metrics> {
        self.0.runtime().metrics()
    }

    /// Starts the service in a container when nobody has configured one.
    ///
    /// `None` means that the settings must name the service: in release
    /// builds, in a profile for production, and with
    /// `SCAFRA_DEV_SERVICES=false`. The definition of the container is not part
    /// of a release build.
    pub async fn dev_service(
        &self,
        container: impl FnOnce() -> Container,
    ) -> Result<Option<Endpoint>, DevError> {
        #[cfg(any(debug_assertions, feature = "test"))]
        {
            if self.is_production()
                || std::env::var("SCAFRA_DEV_SERVICES").as_deref() == Ok("false")
            {
                return Ok(None);
            }
            // Every test program uses the same container.
            let project = if self.is_test() {
                "test"
            } else {
                self.application()
            };
            let container = container();
            let service = container.name().to_owned();
            tokio::task::spawn_blocking(move || container.start(project))
                .await
                .unwrap_or_else(|error| {
                    Err(DevError::Failed {
                        service,
                        reason: error.to_string(),
                    })
                })
                .map(Some)
        }
        #[cfg(not(any(debug_assertions, feature = "test")))]
        {
            drop(container);
            Ok(None)
        }
    }

    /// Runs when the test is over, for example to remove what it stored.
    /// Nothing happens outside tests.
    pub fn at_test_end(&self, work: impl Future<Output = ()> + Send + 'static) {
        if self.is_test() {
            self.0.at_test_end(Box::pin(work));
        }
    }

    /// A name that no other test uses. Put it before the names of keys, topics
    /// and queues, because tests share their services.
    pub fn test_name(&self) -> Option<String> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        self.is_test().then(|| {
            let started = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis();
            format!(
                "test_{started}_{}_{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            )
        })
    }
}
