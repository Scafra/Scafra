//! Configuration and shared state while an application is put together.

use std::{
    future::Future,
    sync::{Arc, Mutex, OnceLock, PoisonError},
    time::{Duration, Instant},
};

use scafra_config::{
    ConfigCapabilities, ConfigError, ConfigLoader, LiveSettings, ScafraConfig, Settings,
};
use scafra_core::GraphExplanation;
use scafra_foundation::{AppInfo, AppRuntime};

/// Version, description and SQL of each migration.
pub type MigrationFiles = &'static [(i64, &'static str, &'static str)];

/// Name and work of each lifecycle function that a library adds.
#[cfg(feature = "worker")]
type Work = Vec<(&'static str, scafra_core::HookFuture)>;

type TestEnd = std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>;

/// What generated code can use to construct components.
#[derive(Clone, Default)]
pub struct GraphContext(Arc<Inner>);

/// A context that does not keep the application in memory.
#[cfg(feature = "worker")]
pub(crate) struct WeakContext(std::sync::Weak<Inner>);

#[cfg(feature = "worker")]
impl WeakContext {
    pub(crate) fn upgrade(&self) -> Option<GraphContext> {
        self.0.upgrade().map(GraphContext)
    }
}

struct Inner {
    loader: ConfigLoader,
    loaded: OnceLock<(ScafraConfig, String)>,
    runtime: Arc<AppRuntime>,
    migrations: Mutex<MigrationFiles>,
    #[cfg(feature = "worker")]
    listeners: OnceLock<Vec<crate::events::Listener>>,
    #[cfg(feature = "test")]
    test_clock: Option<crate::clock::TestClock>,
    #[cfg(feature = "worker")]
    before_start: Mutex<Work>,
    #[cfg(feature = "worker")]
    when_ready: Mutex<Work>,
    #[cfg(feature = "jobs")]
    jobs: OnceLock<crate::Jobs>,
    test: bool,
    /// What remains when a test is over, such as its database.
    at_test_end: Mutex<Vec<TestEnd>>,
    /// What `scafra explain` shows.
    explanation: OnceLock<&'static GraphExplanation>,
    #[cfg(feature = "worker")]
    program: OnceLock<&'static crate::program::Program>,
    /// What was read from the configuration, to read it again.
    #[cfg(feature = "worker")]
    sections: Mutex<Vec<crate::reload::Section>>,
    /// The level of the log, when it was changed while the application runs.
    #[cfg(feature = "worker")]
    log_level: Mutex<Option<scafra_foundation::LogLevel>>,
    /// How long each component took, in the order they were ready.
    constructed: Mutex<Vec<(&'static str, Duration)>>,
}

impl Default for Inner {
    fn default() -> Self {
        Self {
            loader: with_capabilities(ConfigLoader::new()),
            loaded: OnceLock::new(),
            runtime: Arc::default(),
            migrations: Mutex::new(&[]),
            #[cfg(feature = "worker")]
            listeners: OnceLock::new(),
            #[cfg(feature = "test")]
            test_clock: None,
            #[cfg(feature = "worker")]
            before_start: Mutex::default(),
            #[cfg(feature = "worker")]
            when_ready: Mutex::default(),
            #[cfg(feature = "jobs")]
            jobs: OnceLock::new(),
            test: false,
            at_test_end: Mutex::default(),
            explanation: OnceLock::new(),
            #[cfg(feature = "worker")]
            program: OnceLock::new(),
            #[cfg(feature = "worker")]
            sections: Mutex::default(),
            #[cfg(feature = "worker")]
            log_level: Mutex::default(),
            constructed: Mutex::default(),
        }
    }
}

fn with_capabilities(loader: ConfigLoader) -> ConfigLoader {
    loader.capabilities(ConfigCapabilities {
        security: cfg!(feature = "security"),
        jwt: cfg!(feature = "jwt"),
        jwks: cfg!(feature = "jwks"),
        actuator: cfg!(feature = "actuator"),
        scheduler: cfg!(feature = "scheduler"),
        bootui: cfg!(feature = "bootui"),
        openapi: cfg!(feature = "openapi"),
        data: cfg!(feature = "data"),
    })
}

impl GraphContext {
    /// A context that reads this configuration.
    pub fn new(loader: ConfigLoader) -> Self {
        Self(Arc::new(Inner {
            loader: with_capabilities(loader),
            ..Inner::default()
        }))
    }

    /// For one test, which gets databases of its own.
    #[cfg(feature = "test")]
    pub fn for_test(loader: ConfigLoader) -> Self {
        let clock = crate::clock::TestClock::new();
        Self(Arc::new(Inner {
            loader: with_capabilities(loader),
            test_clock: Some(clock.clone()),
            test: true,
            ..Inner::default()
        }))
        .with_clock(clock.clock())
    }

    #[cfg(feature = "test")]
    fn with_clock(self, clock: crate::Clock) -> Self {
        self.0.runtime.set_clock(clock);
        self
    }

    /// The clock of the application, which a test can move.
    #[cfg(feature = "worker")]
    pub fn clock(&self) -> crate::Clock {
        self.0.runtime.clock()
    }

    #[cfg(feature = "test")]
    pub(crate) fn test_clock(&self) -> Option<&crate::clock::TestClock> {
        self.0.test_clock.as_ref()
    }

    /// Remembers how long a provider took.
    pub fn constructed(&self, provider: &'static str, started: Instant) {
        self.0
            .constructed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((provider, started.elapsed()));
    }

    /// Waits for a provider, and remembers how long it took.
    pub async fn construct<T>(&self, provider: &'static str, work: impl Future<Output = T>) -> T {
        let started = Instant::now();
        let value = work.await;
        self.constructed(provider, started);
        value
    }

    /// The components with the slowest first.
    #[allow(dead_code)]
    pub(crate) fn startup_times(&self) -> Vec<(&'static str, Duration)> {
        let mut times = self
            .0
            .constructed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        times.sort_by_key(|(_, time)| std::cmp::Reverse(*time));
        times
    }

    /// Runs with the functions that have `#[on_start]`, after them.
    #[cfg(feature = "worker")]
    #[allow(dead_code)]
    pub(crate) fn before_start(&self, name: &'static str, work: scafra_core::HookFuture) {
        push(&self.0.before_start, name, work);
    }

    /// Runs with the functions that have `#[on_ready]`, after them.
    #[cfg(feature = "worker")]
    #[allow(dead_code)]
    pub(crate) fn when_ready(&self, name: &'static str, work: scafra_core::HookFuture) {
        push(&self.0.when_ready, name, work);
    }

    /// Adds what libraries asked for to the functions of the application.
    #[cfg(feature = "worker")]
    pub fn add_hooks(&self, mut hooks: scafra_core::LifecycleHooks) -> scafra_core::LifecycleHooks {
        let take = |work: &Mutex<Work>| {
            std::mem::take(&mut *work.lock().unwrap_or_else(PoisonError::into_inner))
        };
        hooks.start.extend(take(&self.0.before_start));
        hooks.ready.extend(take(&self.0.when_ready));
        hooks
    }

    #[cfg(feature = "jobs")]
    pub(crate) fn set_jobs(&self, jobs: crate::Jobs) {
        let _ = self.0.jobs.set(jobs);
    }

    #[cfg(feature = "jobs")]
    #[allow(dead_code)]
    pub(crate) fn jobs(&self) -> Option<&crate::Jobs> {
        self.0.jobs.get()
    }

    /// Makes or checks a table that belongs to a library, in the same way as
    /// the migrations of the application.
    #[cfg(feature = "data")]
    #[allow(dead_code)]
    pub(crate) async fn library_table<D: crate::data::Driver>(
        &self,
        database: &crate::Db<D>,
        table: &str,
        definition: &str,
    ) -> Result<(), crate::DataError> {
        let create = self.is_test()
            || crate::launch::asks_for_migrations()
            || self
                .config()
                .is_ok_and(|config| config.data.migrates_at_startup());
        database
            .library_table(table, definition, create)
            .await
            .map_err(crate::data::report)
    }

    #[allow(dead_code)]
    pub(crate) fn is_test(&self) -> bool {
        self.0.test
    }

    #[allow(dead_code)]
    pub(crate) fn at_test_end(&self, work: TestEnd) {
        self.0
            .at_test_end
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(work);
    }

    /// Runs after the application has stopped.
    #[cfg(feature = "test")]
    pub async fn end_test(&self) {
        let work = std::mem::take(
            &mut *self
                .0
                .at_test_end
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        for work in work {
            work.await;
        }
    }

    #[allow(dead_code)]
    pub(crate) fn package_name(&self) -> Option<&'static str> {
        self.0.runtime.info().map(|info| info.name)
    }

    /// Whether missing services may be started in containers.
    #[cfg(feature = "data")]
    #[allow(dead_code)]
    pub(crate) fn dev_services(&self) -> bool {
        std::env::var("SCAFRA_DEV_SERVICES").as_deref() != Ok("false")
            && self.config().is_ok_and(|config| config.data.dev_service)
    }

    /// Where the configuration comes from.
    pub fn loader(&self) -> &ConfigLoader {
        &self.0.loader
    }

    /// Whether the configuration selects a component with `when = "..."`. A
    /// file that cannot be read is reported when the configuration is checked.
    pub fn condition(&self, key: &str, expected: Option<&str>, negated: bool) -> bool {
        let value = self.loader().lookup(key).unwrap_or_default();
        let met = match expected {
            Some(expected) => value.as_deref() == Some(expected),
            None => value.as_deref() == Some("true"),
        };
        met != negated
    }

    /// Loads and validates the framework configuration once.
    pub fn config(&self) -> Result<&ScafraConfig, ConfigError> {
        self.loaded().map(|(config, _)| config)
    }

    /// The active profile, such as `dev`.
    pub fn profile(&self) -> Result<&str, ConfigError> {
        self.loaded().map(|(_, profile)| profile.as_str())
    }

    fn loaded(&self) -> Result<&(ScafraConfig, String), ConfigError> {
        if let Some(loaded) = self.0.loaded.get() {
            return Ok(loaded);
        }
        let loaded = self
            .0
            .loader
            .load_validated_with_profile::<ScafraConfig>()?;
        Ok(self.0.loaded.get_or_init(|| loaded))
    }

    /// What all parts of the application share while it runs.
    pub fn runtime(&self) -> &Arc<AppRuntime> {
        &self.0.runtime
    }

    /// The migrations that are built into the program.
    pub fn set_migrations(&self, files: MigrationFiles) {
        *self
            .0
            .migrations
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = files;
    }

    /// The migrations that are built into the program.
    pub fn migrations(&self) -> MigrationFiles {
        *self
            .0
            .migrations
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Called once, when every component has been constructed.
    #[cfg(feature = "worker")]
    pub fn set_listeners(&self, listeners: Vec<crate::events::Listener>) {
        let _ = self.0.listeners.set(listeners);
    }

    #[cfg(feature = "worker")]
    pub(crate) fn listeners(&self) -> Option<&[crate::events::Listener]> {
        self.0.listeners.get().map(Vec::as_slice)
    }

    #[cfg(feature = "worker")]
    pub(crate) fn downgrade(&self) -> WeakContext {
        WeakContext(Arc::downgrade(&self.0))
    }

    #[cfg(feature = "worker")]
    pub(crate) fn sections(&self) -> std::sync::MutexGuard<'_, Vec<crate::reload::Section>> {
        self.0
            .sections
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Several parts can read the same section, and it is the same for all.
    #[cfg(feature = "worker")]
    fn add_section(&self, section: crate::reload::Section) {
        let mut sections = self.sections();
        if !sections.iter().any(|known| known.name == section.name) {
            sections.push(section);
        }
    }

    #[cfg(feature = "worker")]
    pub(crate) fn log_level(&self) -> Option<scafra_foundation::LogLevel> {
        *self
            .0
            .log_level
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    #[cfg(feature = "worker")]
    pub(crate) fn set_log_level(&self, level: scafra_foundation::LogLevel) {
        *self
            .0
            .log_level
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(level);
    }

    /// What the application is. The first call wins.
    #[cfg(feature = "worker")]
    pub fn set_program(&self, program: &'static crate::program::Program) {
        self.set_application(program.info, program.explanation);
        let _ = self.0.program.set(program);
        scafra_foundation::current::set_process_application(self.runtime());
        crate::reports::register(self, program);
        #[cfg(feature = "devui")]
        if crate::devui::is_enabled(self) {
            crate::reports::requests(self);
        }
    }

    #[cfg(feature = "worker")]
    #[allow(dead_code)]
    pub(crate) fn program(&self) -> Option<&'static crate::program::Program> {
        self.0.program.get().copied()
    }

    /// The first call wins.
    pub fn set_application(&self, info: AppInfo, explanation: &'static GraphExplanation) {
        self.0.runtime.set_info(info);
        let _ = self.0.explanation.set(explanation);
    }

    #[allow(dead_code)]
    pub(crate) fn explanation(&self) -> Option<&'static GraphExplanation> {
        self.0.explanation.get().copied()
    }

    /// HTTP settings that belong to this application.
    #[cfg(feature = "web")]
    pub fn router_options(&self) -> Result<crate::web::RouterOptions, ConfigError> {
        let config = self.config()?;
        let keeps = config.server.login_expiry == scafra_config::LoginExpiry::Forget;
        let keeps = scafra_foundation::carried::KeepAfterExpiry(keeps);
        self.0.runtime.share(keeps);
        #[allow(unused_mut)]
        let mut options = crate::web::RouterOptions {
            runtime: Arc::clone(&self.0.runtime),
            ..crate::router_options(config)
        };
        #[cfg(feature = "openapi")]
        if let (Some(documentation), Some(info)) =
            (&mut options.documentation, self.0.runtime.info())
        {
            documentation.info = self.document_info(info.name, info.version);
        }
        Ok(options)
    }

    /// The title and version of the API description.
    #[cfg(feature = "openapi")]
    pub fn document_info(&self, name: &str, version: &str) -> crate::web::openapi::DocumentInfo {
        match self.config() {
            Ok(config) => crate::startup::document_info(config, name, version),
            Err(_) => crate::web::openapi::DocumentInfo {
                title: name.to_owned(),
                version: version.to_owned(),
                ..Default::default()
            },
        }
    }
}

#[cfg(feature = "worker")]
fn push(list: &Mutex<Work>, name: &'static str, work: scafra_core::HookFuture) {
    list.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((name, work));
}

/// Provider for `Settings<T>` fields.
pub fn load_settings<T>(context: &GraphContext) -> Result<Settings<T>, ConfigError>
where
    T: scafra_config::ConfigProperties
        + serde::de::DeserializeOwned
        + serde::Serialize
        + Default
        + 'static,
    T::Error: std::fmt::Display,
{
    #[cfg(not(feature = "worker"))]
    return Settings::load_from(context.loader());
    #[cfg(feature = "worker")]
    {
        use crate::reload::{Again, Section};
        let (value, written) = scafra_config::Written::of::<T>(context.loader())?;
        context.add_section(Section {
            name: std::any::type_name::<Settings<T>>(),
            prefix: T::CONFIG_PREFIX,
            again: Box::new(move |loader| {
                let changed = written.has_changed::<T>(loader)?;
                Ok(if changed {
                    Again::NeedsRestart
                } else {
                    Again::Same
                })
            }),
        });
        Ok(Settings::new(value))
    }
}

/// Provider for `LiveSettings<T>` fields.
pub fn load_live<T>(context: &GraphContext) -> Result<LiveSettings<T>, ConfigError>
where
    T: scafra_config::ConfigProperties
        + serde::de::DeserializeOwned
        + serde::Serialize
        + Default
        + Send
        + Sync
        + 'static,
    T::Error: std::fmt::Display,
{
    let live = LiveSettings::<T>::load_from(context.loader())?;
    #[cfg(feature = "worker")]
    {
        use crate::reload::{Again, Section};
        let again = live.clone();
        context.add_section(Section {
            name: std::any::type_name::<LiveSettings<T>>(),
            prefix: T::CONFIG_PREFIX,
            again: Box::new(move |loader| {
                let change = again.prepare(loader)?;
                Ok(change.map_or(Again::Same, Again::Changed))
            }),
        });
    }
    Ok(live)
}
