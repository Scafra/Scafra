use std::{future::Future, sync::Arc};

use async_graphql::{
    futures_util::{
        future::{self, Either},
        stream::{self, BoxStream, StreamExt},
    },
    http::{WebSocket, WebSocketProtocols, WsMessage},
    Data, Executor, Request, Response as Answers, ServerError,
};
use scafra::{
    extension::{Extension, Scope},
    prelude::*,
    web::{
        axum::{
            http::{header, HeaderMap, StatusCode},
            response::{Html, IntoResponse},
        },
        Connection, Event, Socket, SocketError,
    },
};
use tokio::sync::{mpsc, Semaphore};

use crate::{schema::Ready, GraphQl, GraphQlSettings};

/// Messages of one client that wait to be read.
const WAITING: usize = 64;
/// Subscriptions of one web socket.
const FOLLOWED: usize = 100;

/// Why the application does not start.
#[derive(Debug, thiserror::Error)]
#[error("one `GraphQl` can only be used once; provide it with `#[provides]`")]
pub struct Used;

/// The address `/graphql`.
#[controller("/graphql")]
pub struct GraphQlRoutes {
    server: Arc<GraphQlServer>,
    extension: Extension,
}

/// The schema with the limits of the configuration.
pub struct GraphQlServer(Ready);

impl std::fmt::Debug for GraphQlServer {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("GraphQlServer")
            .finish_non_exhaustive()
    }
}

/// Used unless the application provides its own.
#[provides(default)]
pub fn server(
    schema: Arc<GraphQl>,
    settings: Settings<GraphQlSettings>,
    extension: Extension,
) -> Result<GraphQlServer, Used> {
    let introspection = settings.introspection;
    let introspection = introspection.unwrap_or(!extension.is_production());
    schema
        .finish(&settings, introspection)
        .map(GraphQlServer)
        .ok_or(Used)
}

fn accepts(headers: &HeaderMap, media: &str) -> bool {
    let accept = headers.get(header::ACCEPT);
    accept
        .and_then(|accept| accept.to_str().ok())
        .is_some_and(|accept| accept.contains(media))
}

#[routes]
impl GraphQlRoutes {
    /// Answers a GraphQL query or mutation, or follows a subscription.
    #[post("/")]
    async fn ask(
        &self,
        headers: HeaderMap,
        live: LiveEvents,
        Json(request): Json<Request>,
    ) -> Response {
        if accepts(&headers, "text/event-stream") {
            let answers = (self.server.0.follow)(request, None);
            let caller = self.caller();
            return live.run(move |sender| caller.run(follow(sender, answers)));
        }
        let answer = (self.server.0.execute)(request).await;
        // The older media type has 200 for everything that is JSON.
        const NEW: &str = "application/graphql-response+json";
        if !accepts(&headers, NEW) {
            return Json(answer).into_response();
        }
        let nothing = answer.is_err() && answer.data == async_graphql::Value::Null;
        // An error with a path comes from a resolver.
        let refused = nothing && answer.errors.iter().all(|error| error.path.is_empty());
        let status = if refused {
            StatusCode::BAD_REQUEST
        } else {
            StatusCode::OK
        };
        (status, [(header::CONTENT_TYPE, NEW)], Json(answer)).into_response()
    }

    /// A web socket for subscriptions.
    #[get("/live")]
    async fn live(&self, socket: Socket) -> Response {
        let ready = self.server.0.clone();
        let socket = socket.protocols([WebSocketProtocols::GraphQLWS.sec_websocket_protocol()]);
        let caller = self.caller();
        socket.open(move |connection| caller.run(talk(connection, ready)))
    }

    /// A page to try queries.
    #[get("/")]
    async fn page(&self) -> Result<Html<&'static str>> {
        if cfg!(debug_assertions) && !self.extension.is_production() {
            Ok(Html(include_str!("page.html")))
        } else {
            Err(AppError::NotFound)
        }
    }
}

impl GraphQlRoutes {
    fn caller(&self) -> Caller {
        Caller {
            scope: self.extension.scope(),
            user: CurrentUser::current(),
        }
    }
}

/// An answer that goes on after the request is still that of its user.
struct Caller {
    scope: Scope,
    user: Option<CurrentUser>,
}

impl Caller {
    async fn run<F: Future>(self, work: F) -> F::Output {
        let work = match self.user {
            Some(user) => Either::Left(user.run(work)),
            None => Either::Right(work),
        };
        self.scope.run(work).await
    }
}

/// As in the protocol GraphQL over SSE.
async fn follow(
    sender: scafra::web::Sender,
    mut answers: BoxStream<'static, Answers>,
) -> Result<(), SocketError> {
    while let Some(answer) = answers.next().await {
        sender.send_json("next", &answer).await?;
    }
    sender
        .send(Event::default().event("complete").data("{}"))
        .await
}

/// One web socket, that can only follow so much.
#[derive(Clone)]
struct Client {
    ready: Ready,
    free: Arc<Semaphore>,
}

impl Executor for Client {
    fn execute(&self, request: Request) -> impl Future<Output = Answers> + Send {
        (self.ready.execute)(request)
    }

    fn execute_stream(
        &self,
        request: Request,
        session: Option<Arc<Data>>,
    ) -> BoxStream<'static, Answers> {
        let Ok(place) = Arc::clone(&self.free).try_acquire_owned() else {
            let error = ServerError::new("too many subscriptions", None);
            return stream::once(future::ready(Answers::from_errors(vec![error]))).boxed();
        };
        (self.ready.follow)(request, session)
            .map(move |answer| {
                let _until_the_end = &place;
                answer
            })
            .boxed()
    }
}

async fn talk(mut connection: Connection, ready: Ready) -> Result<(), SocketError> {
    let (questions, mut asked) = mpsc::channel::<String>(WAITING);
    let client = Client {
        ready,
        free: Arc::new(Semaphore::new(FOLLOWED)),
    };
    let asked = stream::poll_fn(move |context| asked.poll_recv(context));
    let mut answers = WebSocket::new(client, asked, WebSocketProtocols::GraphQLWS);
    loop {
        tokio::select! {
            question = connection.receive_text() => {
                let Some(question) = question else {
                    return Ok(());
                };
                if questions.try_send(question).is_err() {
                    connection.close(1008, "too many messages").await;
                    return Ok(());
                }
            }
            answer = answers.next() => match answer {
                Some(WsMessage::Text(text)) => connection.send_text(text).await?,
                Some(WsMessage::Close(code, reason)) => {
                    connection.close(code, &reason).await;
                    return Ok(());
                }
                None => return Ok(()),
            },
        }
    }
}
