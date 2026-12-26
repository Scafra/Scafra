//! State shared by the parts of one running application.

use std::{
    any::{Any, TypeId},
    collections::HashMap,
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, OnceLock, PoisonError, RwLock,
    },
};

use crate::{metrics::Metrics, report::Report};

type Check = Arc<dyn Fn() -> Pin<Box<dyn Future<Output = bool> + Send>> + Send + Sync>;

/// Readiness, metrics and health checks of one application.
///
/// Extensions add their checks while the application starts. Two applications
/// in one process, for example two tests, never share this state.
pub struct AppRuntime {
    metrics: Arc<Metrics>,
    accepting: AtomicBool,
    checks: Mutex<Vec<(String, Check)>>,
    reports: RwLock<Vec<Report>>,
    info: OnceLock<AppInfo>,
    shared: RwLock<HashMap<TypeId, Box<dyn Any + Send + Sync>>>,
    #[cfg(feature = "clock")]
    clock: OnceLock<crate::clock::Clock>,
    #[cfg(feature = "clock")]
    stopping: tokio::sync::watch::Sender<bool>,
}

/// The address that a request came from, in its extensions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientAddress(pub std::net::IpAddr);

/// Who the other side of a connection is, from a certificate that has been
/// checked. It is in the extensions of each request of the connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerCertificate {
    names: Arc<[String]>,
}

impl PeerCertificate {
    /// The certificate must have been checked before this.
    pub fn verified(names: impl IntoIterator<Item = String>) -> Self {
        Self {
            names: names.into_iter().collect(),
        }
    }

    /// The addresses in the certificate, such as `spiffe://shop/orders`, and
    /// after them the names of hosts, such as `orders.shop.internal`.
    pub fn names(&self) -> &[String] {
        &self.names
    }

    /// The first of the names.
    pub fn name(&self) -> Option<&str> {
        self.names.first().map(String::as_str)
    }
}

/// Which build of which application is running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppInfo {
    /// The name in `Cargo.toml`.
    pub name: &'static str,
    /// The version in `Cargo.toml`.
    pub version: &'static str,
    /// From git, or `SCAFRA_BUILD_COMMIT` when the program was built.
    pub commit: Option<&'static str>,
    /// When the program was built, in UTC.
    pub built_at: Option<&'static str>,
}

impl Default for AppRuntime {
    fn default() -> Self {
        Self {
            metrics: Arc::default(),
            accepting: AtomicBool::new(true),
            checks: Mutex::default(),
            reports: RwLock::default(),
            info: OnceLock::new(),
            shared: RwLock::default(),
            #[cfg(feature = "clock")]
            clock: OnceLock::new(),
            #[cfg(feature = "clock")]
            stopping: tokio::sync::watch::Sender::new(false),
        }
    }
}

impl std::fmt::Debug for AppRuntime {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AppRuntime")
            .field("accepting", &self.is_accepting())
            .finish_non_exhaustive()
    }
}

impl AppRuntime {
    /// What the application measures.
    pub fn metrics(&self) -> &Arc<Metrics> {
        &self.metrics
    }

    /// The first call wins.
    pub fn set_info(&self, info: AppInfo) {
        let _ = self.info.set(info);
    }

    /// Which application it is.
    pub fn info(&self) -> Option<&AppInfo> {
        self.info.get()
    }

    /// Puts a value where every part of the application can find it by its
    /// type. Extensions use it to offer what the framework asks for.
    pub fn share<T: Clone + Send + Sync + 'static>(&self, value: T) {
        self.shared
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(TypeId::of::<T>(), Box::new(value));
    }

    /// Changes a shared value, which begins as its default.
    pub fn change<T: Clone + Default + Send + Sync + 'static>(&self, change: impl FnOnce(&mut T)) {
        let mut shared = self.shared.write().unwrap_or_else(PoisonError::into_inner);
        let value = shared
            .entry(TypeId::of::<T>())
            .or_insert_with(|| Box::new(T::default()));
        if let Some(value) = value.downcast_mut::<T>() {
            change(value);
        }
    }

    /// A value that was shared with `share`.
    pub fn get<T: Clone + Send + Sync + 'static>(&self) -> Option<T> {
        self.shared
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&TypeId::of::<T>())
            .and_then(|value| value.downcast_ref::<T>())
            .cloned()
    }

    /// The first call wins.
    #[cfg(feature = "clock")]
    pub fn set_clock(&self, clock: crate::clock::Clock) {
        self.metrics.guards().set_clock(clock.clone());
        let _ = self.clock.set(clock);
    }

    /// The clock of the application, which a test can move.
    #[cfg(feature = "clock")]
    pub fn clock(&self) -> crate::clock::Clock {
        self.clock.get().cloned().unwrap_or_default()
    }

    /// Ends what never ends by itself, such as open web sockets.
    #[cfg(feature = "clock")]
    pub fn stop(&self) {
        self.stopping.send_replace(true);
    }

    /// Resolves when the application begins to stop.
    #[cfg(feature = "clock")]
    pub fn stopped(&self) -> impl Future<Output = ()> + Send + 'static {
        let mut stopping = self.stopping.subscribe();
        async move {
            // Without a sender the application is gone.
            let _ = stopping.wait_for(|stopping| *stopping).await;
        }
    }

    /// Readiness reports `DOWN` when this is `false`, so a load balancer stops
    /// sending requests before the server closes its listener.
    pub fn set_accepting(&self, accepting: bool) {
        self.accepting.store(accepting, Ordering::Release);
    }

    /// Whether the application takes new requests.
    pub fn is_accepting(&self) -> bool {
        self.accepting.load(Ordering::Acquire)
    }

    /// Adds a dependency check that readiness evaluates.
    pub fn add_health_check<F, Fut>(&self, name: impl Into<String>, check: F)
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = bool> + Send + 'static,
    {
        self.checks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((name.into(), Arc::new(move || Box::pin(check()))));
    }

    /// Adds a report, or replaces the one with the same name.
    pub fn add_report(&self, report: Report) {
        let mut reports = self.reports.write().unwrap_or_else(PoisonError::into_inner);
        match reports
            .iter_mut()
            .find(|other| other.name() == report.name())
        {
            Some(other) => *other = report,
            None => reports.push(report),
        }
    }

    /// Everything that can be read while the application runs.
    pub fn reports(&self) -> Vec<Report> {
        self.reports
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// One of them by its name.
    pub fn report(&self, name: &str) -> Option<Report> {
        self.reports
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .find(|report| report.name() == name)
            .cloned()
    }

    /// The checks behind `/health` and `/ready`.
    pub fn health_checks(&self) -> Vec<(String, Check)> {
        self.checks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}
