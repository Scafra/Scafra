//! Who is calling, also where there is no request.

use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex, PoisonError},
    time::SystemTime,
};

use axum::http::{request::Parts, HeaderValue};

use crate::{authentication::Principal, AuditEvent};

/// The authenticated caller. Use it as an argument in a protected route.
///
/// A route that can be reached without authentication answers 401 when it asks
/// for the caller. Use `Option<CurrentUser>` when both cases are valid.
///
/// The caller is also known in everything that the route calls, which is how
/// `#[authorize(...)]` works on services. Work that is not part of a request,
/// such as a job, has no caller until it takes one with [`CurrentUser::run`]:
///
/// ```ignore
/// CurrentUser::new("nightly-export")
///     .with_roles(["exporter"])
///     .run(reports.export_all())
///     .await?;
/// ```
#[derive(Clone, PartialEq, Eq)]
pub struct CurrentUser(pub(crate) Arc<Principal>);

pub(crate) struct Caller {
    user: Option<CurrentUser>,
    /// What was refused. The request records it when it ends.
    refused: Mutex<Vec<AuditEvent>>,
    /// Work that goes on after the answer, such as a web socket, has no
    /// request that records later, so a refusal is logged at once.
    is_after_answer: bool,
}

impl Caller {
    pub(crate) fn new(user: Option<CurrentUser>) -> Arc<Self> {
        Arc::new(Self {
            user,
            refused: Mutex::default(),
            is_after_answer: false,
        })
    }

    pub(crate) fn take_refused(&self) -> Vec<AuditEvent> {
        std::mem::take(&mut *self.refused.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

tokio::task_local! {
    static CALLER: Arc<Caller>;
}

impl std::fmt::Debug for CurrentUser {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CurrentUser")
            .finish_non_exhaustive()
    }
}

impl CurrentUser {
    /// A user that your own code has recognised, for a login or for work
    /// without a request. It does not change who made the current request.
    pub fn new(name: impl Into<String>) -> Self {
        Self(Arc::new(Principal {
            name: Some(name.into()),
            ..Principal::default()
        }))
    }

    /// The user has these roles.
    pub fn with_roles<I: Into<String>>(mut self, roles: impl IntoIterator<Item = I>) -> Self {
        Arc::make_mut(&mut self.0).roles = roles.into_iter().map(Into::into).collect();
        self
    }

    /// The user has these scopes.
    pub fn with_scopes<I: Into<String>>(mut self, scopes: impl IntoIterator<Item = I>) -> Self {
        Arc::make_mut(&mut self.0).scopes = scopes.into_iter().map(Into::into).collect();
        self
    }

    /// The customer that the user belongs to, when customers share the
    /// application.
    pub fn with_tenant(mut self, tenant: impl Into<String>) -> Self {
        Arc::make_mut(&mut self.0).tenant = Some(tenant.into());
        self
    }

    /// What [`CurrentUser::with_tenant`] said, or the claim `tenant` of a token.
    pub fn tenant(&self) -> Option<&str> {
        self.0.tenant.as_deref()
    }

    /// The `sub` claim of a token, or the name that the user signed in with.
    /// A shared bearer token does not identify anyone.
    pub fn name(&self) -> Option<&str> {
        self.0.name.as_deref()
    }

    /// Whether the user has this role.
    pub fn has_role(&self, role: &str) -> bool {
        self.0.roles.contains(role)
    }

    /// Whether the user has this scope.
    pub fn has_scope(&self, scope: &str) -> bool {
        self.0.scopes.contains(scope)
    }

    /// In no particular order.
    pub fn roles(&self) -> impl Iterator<Item = &str> {
        self.0.roles.iter().map(String::as_str)
    }

    /// In no particular order.
    pub fn scopes(&self) -> impl Iterator<Item = &str> {
        self.0.scopes.iter().map(String::as_str)
    }

    /// The login is good until then, such as the end of a session. A web
    /// socket or a stream that it opened ends then, and the user is no longer
    /// [`CurrentUser::current`] after it.
    pub fn with_expiry(mut self, ends: SystemTime) -> Self {
        Arc::make_mut(&mut self.0).ends = Some(ends);
        self
    }

    /// When the login runs out: the `exp` of a token, or the end of a session.
    /// `None` for a login that does not, such as a password.
    pub fn expires(&self) -> Option<SystemTime> {
        self.0.ends
    }

    /// The caller of the code that is running now. Nobody after the login has
    /// run out, also in a web socket that is still open.
    pub fn current() -> Option<Self> {
        let user = CALLER
            .try_with(|caller| caller.user.clone())
            .ok()
            .flatten()?;
        (!user.has_expired()).then_some(user)
    }

    /// Whether there is a caller whose login has run out. Such work is for
    /// nobody, and nobody may then choose a tenant for it.
    #[doc(hidden)]
    pub fn has_expired_caller() -> bool {
        let user = CALLER.try_with(|caller| caller.user.clone()).ok().flatten();
        user.is_some_and(|user| user.has_expired())
    }

    /// By the clock of the application, which a test moves.
    fn has_expired(&self) -> bool {
        let Some(ends) = self.0.ends else {
            return false;
        };
        let application = scafra_foundation::current::application();
        let clock = application.map(|application| application.clock());
        clock.unwrap_or_default().now() >= ends
    }

    /// Runs `work` with this user as the caller.
    pub async fn run<F: Future>(self, work: F) -> F::Output {
        let caller = Caller::new(Some(self));
        let output = with_caller(&caller, work).await;
        // Inside a request they are recorded with it.
        for event in caller.take_refused() {
            keep(event);
        }
        output
    }
}

/// Takes the caller of the running request to work that goes on after the
/// answer, such as a web socket. The work ends when the login runs out.
#[doc(hidden)]
pub fn carry_caller() -> Option<scafra_foundation::carried::Carried> {
    let user = CALLER
        .try_with(|caller| caller.user.clone())
        .ok()
        .flatten()?;
    let ends = user.expires();
    let caller = Arc::new(Caller {
        user: Some(user),
        refused: Mutex::default(),
        is_after_answer: true,
    });
    let enter = move |work: &mut dyn FnMut()| CALLER.sync_scope(Arc::clone(&caller), work);
    Some(scafra_foundation::carried::Carried::new(enter).until(ends))
}

/// Runs a request. Nobody is the caller when there is no user, also when the
/// server itself was started by someone.
pub(crate) fn with_caller<F: Future>(
    caller: &Arc<Caller>,
    work: F,
) -> impl Future<Output = F::Output> {
    CALLER.scope(Arc::clone(caller), work)
}

/// Somebody asked for what they may not have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessDenied {
    /// Nobody has signed in.
    Unauthenticated,
    /// The user is known, but may not do this.
    Forbidden,
}

impl std::fmt::Display for AccessDenied {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Unauthenticated => "there is no user to check the policy against",
            Self::Forbidden => "the policy does not allow this",
        })
    }
}

impl std::error::Error for AccessDenied {}

/// Used by `#[authorize(...)]`.
#[doc(hidden)]
pub fn caller() -> Result<CurrentUser, AccessDenied> {
    CurrentUser::current().ok_or(AccessDenied::Unauthenticated)
}

/// Used by `#[authorize(...)]`.
#[doc(hidden)]
pub fn allow(user: &CurrentUser, policy: &'static str, allowed: bool) -> Result<(), AccessDenied> {
    if allowed {
        return Ok(());
    }
    let event = AuditEvent::new("access_denied").user(user).detail(policy);
    keep(event);
    Err(AccessDenied::Forbidden)
}

fn keep(event: AuditEvent) {
    let kept = CALLER.try_with(|caller| {
        if caller.is_after_answer {
            return false;
        }
        caller
            .refused
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(event.clone());
        true
    });
    if kept != Ok(true) {
        crate::audit::log(&event);
    }
}

/// Why it could not be found out who a caller is.
pub type AuthenticationError = Box<dyn std::error::Error + Send + Sync>;

type Answer<'a> =
    Pin<Box<dyn Future<Output = Result<Option<CurrentUser>, AuthenticationError>> + Send + 'a>>;

/// Another way to recognise a caller, besides the `Authorization` header.
///
/// Give it to the application with `Extension::authenticate_with`. `None` means
/// that the request has nothing for it, or that what it has is not valid. An
/// error means that nobody can say, and the request ends with status 500.
pub trait Authenticate: Send + Sync {
    /// Finds the user of a request. `None` lets the next one try.
    fn authenticate<'a>(&'a self, parts: &'a Parts) -> Answer<'a>;

    /// For `WWW-Authenticate` when a login is missing.
    fn challenge(&self) -> HeaderValue;
}

/// What the application was given, in the order that it is asked.
#[derive(Clone, Default)]
pub struct Authenticators(pub Vec<Arc<dyn Authenticate>>);

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_caller_is_known_inside_only() {
        assert_eq!(caller().err(), Some(AccessDenied::Unauthenticated));
        let ada = CurrentUser::new("ada").with_roles(["clerk"]);
        ada.clone()
            .run(async {
                let user = caller().expect("a caller");
                assert_eq!(user, ada);
                assert!(user.has_role("clerk") && !user.has_role("admin"));
                with_caller(&Caller::new(None), async {
                    assert!(CurrentUser::current().is_none())
                })
                .await;
            })
            .await;
        assert!(CurrentUser::current().is_none());
    }

    #[tokio::test]
    async fn nobody_is_the_caller_after_the_login_runs_out() {
        let application = Arc::new(scafra_foundation::AppRuntime::default());
        let clock = scafra_foundation::clock::TestClock::new();
        application.set_clock(clock.clock());
        let ends = clock.now() + std::time::Duration::from_secs(60);
        let ada = CurrentUser::new("ada").with_expiry(ends);
        assert_eq!(ada.expires(), Some(ends));
        assert_eq!(CurrentUser::new("ada").expires(), None);
        let work = ada.run(async {
            assert!(caller().is_ok());
            clock.advance(std::time::Duration::from_secs(59));
            assert!(caller().is_ok());
            clock.advance(std::time::Duration::from_secs(1));
            assert_eq!(caller().err(), Some(AccessDenied::Unauthenticated));
        });
        scafra_foundation::current::within(application, work).await;
    }

    #[tokio::test]
    async fn the_caller_is_carried_to_work_after_the_answer() {
        assert!(carry_caller().is_none(), "nobody to carry");
        let ends = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
        let ada = CurrentUser::new("ada").with_expiry(ends);
        let application = Arc::new(scafra_foundation::AppRuntime::default());
        application.change::<scafra_foundation::carried::Carriers>(|carriers| {
            carriers.add("caller", carry_caller);
        });
        let request = with_caller(&Caller::new(Some(ada.clone())), async {
            scafra_foundation::carried::RequestContext::capture()
        });
        let context = scafra_foundation::current::within(application, request).await;
        assert_eq!(context.ends(), Some(ends));
        let later = context.within(async { CurrentUser::current() }).await;
        assert_eq!(later, Ok(Some(ada.clone())));
        // Refusals after the answer are logged at once: nobody records later.
        let refused = Arc::new(Caller {
            user: Some(ada),
            refused: Mutex::default(),
            is_after_answer: true,
        });
        with_caller(&refused, async {
            let user = caller().expect("a caller");
            assert_eq!(allow(&user, "never", false), Err(AccessDenied::Forbidden));
        })
        .await;
        assert!(refused.take_refused().is_empty());
    }
}
