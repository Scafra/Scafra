//! What has happened to accounts and access.

use std::{borrow::Cow, future::Future, pin::Pin, sync::Arc};

use axum::http::{request::Parts, Extensions};
use scafra_foundation::{correlation::Correlation, AppRuntime, ClientAddress};

use crate::CurrentUser;

/// One line in the audit log.
///
/// Names are written as they are. Never put a password, a token or a code into
/// an event.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct AuditEvent {
    /// Such as `login`, `login_failed`, `logout`, `access_denied` and
    /// `roles_changed`.
    pub kind: Cow<'static, str>,
    /// Who did it.
    pub user: Option<String>,
    /// Whom or what it was done to, when that is not the user.
    pub target: Option<String>,
    /// More about it, for people.
    pub detail: Option<String>,
    /// The address of the client.
    pub client: Option<String>,
    /// The method and path.
    pub request: Option<String>,
    /// The same as in the log and in `x-request-id`.
    pub request_id: Option<String>,
}

impl AuditEvent {
    /// Something that happened, such as `order_refunded`.
    pub fn new(kind: impl Into<Cow<'static, str>>) -> Self {
        Self {
            kind: kind.into(),
            user: CurrentUser::current().and_then(|user| user.name().map(str::to_owned)),
            target: None,
            detail: None,
            client: None,
            request: None,
            request_id: None,
        }
    }

    /// Who did it.
    pub fn user(mut self, user: &CurrentUser) -> Self {
        self.user = user.name().map(str::to_owned);
        self
    }

    /// Who did it, by name.
    pub fn user_name(mut self, name: impl Into<String>) -> Self {
        self.user = Some(name.into());
        self
    }

    /// What it was done to.
    pub fn target(mut self, target: impl Into<String>) -> Self {
        self.target = Some(target.into());
        self
    }

    /// More about it. Leave out secrets and personal data.
    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    /// Adds the address of the client and the path, without the query.
    pub fn request(mut self, parts: &Parts) -> Self {
        self.client = parts
            .extensions
            .get::<ClientAddress>()
            .map(|address| address.0.to_string());
        let path = parts
            .extensions
            .get::<axum::extract::OriginalUri>()
            .map_or(parts.uri.path(), |uri| uri.0.path());
        self.request = Some(format!("{} {path}", parts.method));
        self.request_id = parts
            .extensions
            .get::<Correlation>()
            .map(|ids| ids.request_id.to_string());
        self
    }
}

/// What an event says about its request, for the few requests that have one.
/// It costs a request without events next to nothing.
pub(crate) struct Origin {
    runtime: Option<Arc<AppRuntime>>,
    client: Option<ClientAddress>,
    method: axum::http::Method,
    uri: axum::http::Uri,
    correlation: Option<Correlation>,
}

impl Origin {
    pub(crate) fn of<B>(request: &axum::http::Request<B>) -> Self {
        let extensions = request.extensions();
        let original = extensions.get::<axum::extract::OriginalUri>();
        Self {
            runtime: extensions.get().cloned(),
            client: extensions.get().copied(),
            method: request.method().clone(),
            uri: original.map_or_else(|| request.uri().clone(), |uri| uri.0.clone()),
            correlation: extensions.get().cloned(),
        }
    }

    pub(crate) async fn record(self, events: Vec<AuditEvent>) {
        for event in events {
            let event = AuditEvent {
                client: self.client.map(|address| address.0.to_string()),
                request: Some(format!("{} {}", self.method, self.uri.path())),
                request_id: self
                    .correlation
                    .as_ref()
                    .map(|ids| ids.request_id.to_string()),
                ..event
            };
            match &self.runtime {
                Some(runtime) => Audit::new(Arc::clone(runtime)).record(event).await,
                None => log(&event),
            }
        }
    }
}

/// Why an event could not be saved.
pub type AuditError = Box<dyn std::error::Error + Send + Sync>;

/// Keeps events somewhere besides the log.
pub trait AuditSink: Send + Sync {
    /// `at` is milliseconds since 1970.
    fn record<'a>(
        &'a self,
        at: i64,
        event: &'a AuditEvent,
    ) -> Pin<Box<dyn Future<Output = Result<(), AuditError>> + Send + 'a>>;
}

/// The audit log. Logins, logouts and refused requests are recorded by the
/// framework. Record what your own code changes:
///
/// ```ignore
/// audit.record(AuditEvent::new("roles_changed").target("bob").detail("+admin")).await;
/// ```
///
/// Each event is a line in the log with the target `scafra::audit`. Set
/// `security.audit.database: true` to keep them in the table `scafra_audit` too.
///
/// Another library can keep them with `Extension::share`, which takes an
/// `Arc<dyn AuditSink>`.
#[derive(Clone)]
pub struct Audit(Arc<AppRuntime>);

impl std::fmt::Debug for Audit {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Audit").finish_non_exhaustive()
    }
}

impl Audit {
    /// Writes to the log of this application.
    pub fn new(runtime: Arc<AppRuntime>) -> Self {
        Self(runtime)
    }

    /// The event is in the log even when the other place fails.
    pub async fn record(&self, event: AuditEvent) {
        log(&event);
        if let Some(sink) = self.0.get::<Arc<dyn AuditSink>>() {
            if let Err(error) = sink.record(self.0.clock().unix_millis(), &event).await {
                scafra_foundation::error!(%error, kind = %event.kind, "an audit event was only logged");
            }
        }
    }
}

/// Records an event of a request, also in applications without the component.
pub async fn record(parts: &Extensions, event: AuditEvent) {
    match parts.get::<Arc<AppRuntime>>() {
        Some(runtime) => Audit::new(Arc::clone(runtime)).record(event).await,
        None => log(&event),
    }
}

pub(crate) fn log(event: &AuditEvent) {
    let text = |value: &Option<String>| value.clone().unwrap_or_default();
    scafra_foundation::info!(
        target: "scafra::audit",
        kind = %event.kind,
        user = text(&event.user),
        subject = text(&event.target),
        detail = text(&event.detail),
        client = text(&event.client),
        request = text(&event.request),
        "audit"
    );
}
