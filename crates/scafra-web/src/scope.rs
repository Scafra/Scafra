//! Values that live as long as one request.

use std::{
    any::{Any, TypeId},
    collections::HashMap,
    future::Future,
    ops::Deref,
    pin::Pin,
    sync::Arc,
};

use axum::{
    extract::{FromRequestParts, Request},
    http::{request::Parts, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    Router,
};

/// Implemented by `#[service(scope = request)]` and
/// `#[provides(scope = request)]`.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not created for each request",
    label = "not a request-scoped component",
    note = "add `scope = request` to its `#[service]` or `#[provides]`, or inject a singleton as `Arc<{Self}>`"
)]
pub trait RequestScoped: Send + Sync + 'static {}

type Creation<'a, T> = Pin<Box<dyn Future<Output = Result<T, Response>> + Send + 'a>>;
type Create<T> = dyn for<'a> Fn(&'a mut Parts) -> Creation<'a, T> + Send + Sync;

#[doc(hidden)]
pub struct ScopeFactory<T>(Arc<Create<T>>);

#[doc(hidden)]
pub fn scope_factory<T, F>(create: F) -> ScopeFactory<T>
where
    F: for<'a> Fn(&'a mut Parts) -> Creation<'a, T> + Send + Sync + 'static,
{
    ScopeFactory(Arc::new(create))
}

/// How each request-scoped type of the application is created.
#[doc(hidden)]
#[derive(Default)]
pub struct RequestScopes(HashMap<TypeId, Box<dyn Any + Send + Sync>>);

#[derive(Clone)]
struct Scopes(Arc<RequestScopes>);

impl RequestScopes {
    pub fn add<T: RequestScoped>(&mut self, factory: ScopeFactory<T>) {
        self.0.insert(TypeId::of::<T>(), Box::new(factory));
    }

    pub fn install(self, router: Router) -> Router {
        let scopes = Scopes(Arc::new(self));
        router.layer(axum::middleware::from_fn(
            move |mut request: Request, next: Next| {
                request.extensions_mut().insert(scopes.clone());
                next.run(request)
            },
        ))
    }

    fn factory<T: RequestScoped>(&self) -> Option<Arc<Create<T>>> {
        self.0
            .get(&TypeId::of::<T>())?
            .downcast_ref::<ScopeFactory<T>>()
            .map(|factory| Arc::clone(&factory.0))
    }
}

/// A request-scoped component in a route or in another request-scoped
/// component. Everything in one request sees the same value.
///
/// ```ignore
/// #[get("/orders")]
/// async fn list(Scoped(tenant): Scoped<Tenant>, orders: Arc<OrderService>) -> Json<Vec<Order>>
/// ```
#[derive(Debug)]
pub struct Scoped<T>(pub Arc<T>);

impl<T> Clone for Scoped<T> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<T> Deref for Scoped<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

impl<S: Send + Sync, T: RequestScoped> FromRequestParts<S> for Scoped<T> {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Response> {
        if let Some(existing) = parts.extensions.get::<Self>() {
            return Ok(existing.clone());
        }
        let factory = parts
            .extensions
            .get::<Scopes>()
            .and_then(|scopes| scopes.0.factory::<T>());
        let Some(factory) = factory else {
            tracing::error!(
                component = std::any::type_name::<T>(),
                "the request-scoped component is not part of the application graph"
            );
            return Err(StatusCode::INTERNAL_SERVER_ERROR.into_response());
        };
        let value = Self(Arc::new(factory(parts).await?));
        parts.extensions.insert(value.clone());
        Ok(value)
    }
}
