use std::{
    borrow::Cow,
    sync::{Arc, Mutex, OnceLock, PoisonError},
};

use crate::{errors::hide, GraphQlSettings};
use async_graphql::{
    futures_util::{
        future::BoxFuture,
        stream::{BoxStream, StreamExt},
    },
    registry::Registry,
    Context, Data, ObjectType, Request, Response, SchemaBuilder, SubscriptionType,
};

/// Makes a component the root of the subscriptions:
/// `Schema::build(queries, changes, Live(news))`.
#[derive(Debug)]
pub struct Live<T>(pub Arc<T>);

impl<T: SubscriptionType> SubscriptionType for Live<T> {
    fn type_name() -> Cow<'static, str> {
        T::type_name()
    }

    fn create_type_info(registry: &mut Registry) -> String {
        T::create_type_info(registry)
    }

    fn create_field_stream<'a>(&'a self, ctx: &'a Context<'_>) -> Option<BoxStream<'a, Response>> {
        self.0.create_field_stream(ctx)
    }
}

type Execute = dyn Fn(Request) -> BoxFuture<'static, Response> + Send + Sync;
type Follow = dyn Fn(Request, Option<Arc<Data>>) -> BoxStream<'static, Response> + Send + Sync;

/// A schema that is ready to answer.
#[derive(Clone)]
pub(crate) struct Ready {
    pub(crate) execute: Arc<Execute>,
    pub(crate) follow: Arc<Follow>,
}

/// The schema that answers, and its text.
type Finish = Box<dyn FnOnce(&GraphQlSettings, bool) -> (Ready, String) + Send>;

/// The schema of the application. Provide one, and `/graphql` answers.
#[derive(Clone)]
pub struct GraphQl(Arc<Inner>);

struct Inner {
    finish: Mutex<Option<Finish>>,
    sdl: OnceLock<String>,
}

impl std::fmt::Debug for GraphQl {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("GraphQl").finish_non_exhaustive()
    }
}

impl GraphQl {
    /// Takes `Schema::build(...)`. The limits of the configuration are added to
    /// it.
    pub fn new<Q, M, S>(schema: SchemaBuilder<Q, M, S>) -> Self
    where
        Q: ObjectType + 'static,
        M: ObjectType + 'static,
        S: SubscriptionType + 'static,
    {
        Self(Arc::new(Inner {
            sdl: OnceLock::new(),
            finish: Mutex::new(Some(Box::new(move |settings, introspection| {
                let mut schema = schema
                    .limit_depth(settings.depth)
                    .limit_complexity(settings.complexity);
                if !introspection {
                    // A suggestion says what the names are, too.
                    schema = schema.disable_introspection().disable_suggestions();
                }
                let schema = schema.finish();
                let live = schema.clone();
                let sdl = schema.sdl();
                let ready = Ready {
                    execute: Arc::new(move |request| {
                        let schema = schema.clone();
                        Box::pin(async move { hide(schema.execute(request).await) })
                    }),
                    follow: Arc::new(move |request, session| {
                        let answers = match session {
                            Some(session) => {
                                live.execute_stream_with_session_data(request, session)
                            }
                            None => live.execute_stream(request),
                        };
                        answers.map(hide).boxed()
                    }),
                };
                (ready, sdl)
            }))),
        }))
    }

    /// The schema as text, for a file that other programs are made from. It is
    /// empty until the application has been put together.
    pub fn sdl(&self) -> &str {
        self.0.sdl.get().map_or("", String::as_str)
    }

    /// `None` when another component has used it.
    pub(crate) fn finish(&self, settings: &GraphQlSettings, introspection: bool) -> Option<Ready> {
        let mut finish = self.0.finish.lock().unwrap_or_else(PoisonError::into_inner);
        let (ready, sdl) = finish.take()?(settings, introspection);
        self.0.sdl.get_or_init(|| sdl);
        Some(ready)
    }
}
