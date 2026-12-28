//! What a managed application does around each request, as one layer.
//!
//! Axum puts each layer in a box, and a request copies every box that is
//! inside the one it passes. A dozen small layers cost more than most handlers
//! do, so here they are functions that call each other.

use std::{
    convert::Infallible,
    future::{ready, Future},
    panic::AssertUnwindSafe,
    sync::Arc,
    time::Duration,
};

use crate::{
    compression::Encodings, limits::Exceptions, observe::Observation, rate::RateLimit,
    RouterOptions,
};
use axum::{
    extract::{DefaultBodyLimit, Request},
    response::Response,
    routing::Route,
    Router,
};
use futures_util::FutureExt;
use tower::{layer::layer_fn, service_fn, Service, ServiceExt};

struct Stack {
    observation: Observation,
    compression: bool,
    rate_limit: Option<RateLimit>,
    timeout: Option<Duration>,
    max_body: usize,
    exceptions: Exceptions,
    #[cfg(feature = "security")]
    security: scafra_security::SecurityContext,
}

// A future inside another is copied into it, and an `async` function keeps its
// arguments beside what it awaits. A dozen of them made the state of a request
// 18 kB. So nothing here is `async`: the work before the answer is done at
// once, and the work after it is a function.
impl Stack {
    /// What sees every request once, whatever becomes of it.
    fn outside<N, F>(&self, request: Request, next: N) -> impl Future<Output = Response>
    where
        N: FnOnce(Request) -> F,
        F: Future<Output = Response>,
    {
        let speaks_grpc = crate::grpc::is_grpc(request.headers());
        let encodings = self.compression.then(|| Encodings::of(request.headers()));
        crate::observe::observe(&self.observation, request, next).map(move |mut response| {
            if speaks_grpc {
                response = crate::grpc::translate(response);
            }
            match encodings {
                Some(encodings) => encodings.apply(response),
                None => response,
            }
        })
    }

    /// What can refuse a request, or give up on it.
    fn inside<N, F>(self: &Arc<Self>, request: Request, next: N) -> impl Future<Output = Response>
    where
        N: FnOnce(Request) -> F + Send + 'static,
        F: Future<Output = Response> + Send + 'static,
    {
        let Some(limit) = self.rate_limit else {
            return self.within_limits(request, next).left_future();
        };
        let stack = Arc::clone(self);
        let limited = async move {
            let (parts, body) = request.into_parts();
            match limit.check(&parts).await {
                Ok(()) => {
                    let request = Request::from_parts(parts, body);
                    stack.within_limits(request, next).await
                }
                Err(response) => response,
            }
        };
        limited.boxed().right_future()
    }

    fn within_limits<N, F>(&self, request: Request, next: N) -> impl Future<Output = Response>
    where
        N: FnOnce(Request) -> F,
        F: Future<Output = Response>,
    {
        if let Some(refused) = crate::versioning::refused(&request) {
            return ready(refused).right_future();
        }
        let limits = self.exceptions.find(&request);
        let max_body = limits
            .and_then(|limits| limits.body)
            .unwrap_or(self.max_body);
        let timeout = self
            .timeout
            .map(|timeout| limits.and_then(|limits| limits.timeout).unwrap_or(timeout));
        let (request, watch) = match crate::limits::enclose(request, max_body) {
            Ok(enclosed) => enclosed,
            Err(response) => return ready(response).right_future(),
        };
        let answer = self
            .enter(request, next)
            .map(move |response| crate::limits::judge(watch, response));
        AssertUnwindSafe(crate::limits::before(timeout, answer))
            .catch_unwind()
            .map(|answer| answer.unwrap_or_else(crate::routing::panicked))
            .left_future()
    }

    #[cfg_attr(not(feature = "security"), allow(unused_mut))]
    fn enter<N, F>(&self, mut request: Request, next: N) -> impl Future<Output = Response>
    where
        N: FnOnce(Request) -> F,
        F: Future<Output = Response>,
    {
        #[cfg(feature = "security")]
        if let Err(response) = self.security.prepare(&mut request) {
            return ready(response).right_future();
        }
        #[cfg(feature = "security")]
        return next(request).left_future();
        #[cfg(not(feature = "security"))]
        next(request)
    }
}

/// Routes never fail and are always ready.
pub(crate) fn run<S>(service: S, request: Request) -> impl Future<Output = Response>
where
    S: Service<Request, Response = Response, Error = Infallible>,
{
    service.oneshot(request).map(|answer| match answer {
        Ok(response) => response,
        Err(never) => match never {},
    })
}

/// Everything around the routes of a managed application.
pub(crate) fn install(router: Router, options: &RouterOptions, exceptions: Exceptions) -> Router {
    let runtime = &options.runtime;
    runtime.share(crate::live::AllowedOrigins(
        options.socket_origins.clone().into(),
    ));
    runtime.share(Arc::new(crate::rate::LocalRates::default()));
    // Sockets and streams of events are for the user who opened them.
    #[cfg(feature = "security")]
    runtime.change::<scafra_foundation::carried::Carriers>(|carriers| {
        carriers.add("caller", scafra_security::carry_caller);
    });
    let stack = Arc::new(Stack {
        observation: Observation {
            runtime: runtime.clone(),
            problem_details: options.problem_details,
            security_headers: options.security_headers,
            trusted_proxies: options.trusted_proxies.clone().into(),
            requests: runtime.get(),
        },
        compression: options.compression,
        rate_limit: options.rate_limit.map(|limit| limit.named("everything")),
        timeout: options.request_timeout,
        max_body: options.max_request_body_bytes,
        exceptions,
        #[cfg(feature = "security")]
        security: scafra_security::SecurityContext::new(
            options.security.clone(),
            runtime.get().unwrap_or_default(),
        ),
    });
    let router = if options.max_request_body_bytes > LIMIT_OF_AXUM {
        router.layer(DefaultBodyLimit::max(options.max_request_body_bytes))
    } else {
        router
    };
    if let Some(cors) = &options.cors {
        // A preflight is answered between the two halves.
        let inner = Arc::clone(&stack);
        let inside = layer_fn(move |route: Route| {
            let stack = Arc::clone(&inner);
            service_fn(move |request: Request| {
                let route = route.clone();
                stack
                    .inside(request, |request| run(route, request))
                    .map(Ok::<_, Infallible>)
            })
        });
        let outside = layer_fn(move |route: Route| {
            let stack = Arc::clone(&stack);
            service_fn(move |request: Request| {
                let route = route.clone();
                stack
                    .outside(request, |request| run(route, request))
                    .map(Ok::<_, Infallible>)
            })
        });
        let router = crate::routing::with_cors(router.layer(inside), cors.clone());
        return ready_to_run(router.layer(outside));
    }
    let both = layer_fn(move |route: Route| {
        let stack = Arc::clone(&stack);
        service_fn(move |request: Request| {
            let (inner, route) = (Arc::clone(&stack), route.clone());
            let next = move |request| inner.inside(request, |request| run(route, request));
            stack.outside(request, next).map(Ok::<_, Infallible>)
        })
    });
    ready_to_run(router.layer(both))
}

/// Axum makes the routes again for each request until it has their state.
fn ready_to_run(router: Router) -> Router {
    router.with_state(())
}

/// Extractors of Axum stop at 2 MB unless a request says something else.
const LIMIT_OF_AXUM: usize = 2_097_152;
