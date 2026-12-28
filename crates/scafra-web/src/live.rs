//! Web sockets and server-sent events. Both end when the application stops.

use std::{
    future::Future,
    marker::PhantomData,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    time::Duration,
};

use axum::{
    extract::{
        ws::{self, WebSocket, WebSocketUpgrade},
        FromRequestParts,
    },
    http::{header, request::Parts, uri::Authority, HeaderMap},
    response::{
        sse::{self, KeepAlive, Sse},
        IntoResponse, Response,
    },
};
use futures_core::Stream;
use futures_util::FutureExt;
use scafra_foundation::{
    carried::{Expired, RequestContext, Within},
    AppRuntime,
};
use serde::{de::DeserializeOwned, Serialize};

use crate::Problem;

pub use axum::extract::ws::Message;

/// How often a quiet socket is asked whether it is still there.
const PING: Duration = Duration::from_secs(25);

/// A message from the client is at most this large, unless
/// [`Socket::max_message`] says something else.
const MAX_MESSAGE: usize = 64 * 1024;

type Stopped = Pin<Box<dyn Future<Output = ()> + Send>>;

fn stopped(parts: &Parts) -> Stopped {
    match parts.extensions.get::<Arc<AppRuntime>>() {
        Some(runtime) => Box::pin(runtime.stopped()),
        None => Box::pin(std::future::pending()),
    }
}

/// Origins that may open web sockets, besides the application's own.
#[derive(Debug, Clone, Default)]
pub(crate) struct AllowedOrigins(pub(crate) Arc<[String]>);

/// A request to open a web socket.
///
/// ```ignore
/// #[get("/chat")]
/// #[authenticated]
/// async fn chat(socket: Socket, user: CurrentUser, rooms: Arc<Rooms>) -> Response {
///     socket.open(move |mut connection| async move {
///         while let Some(text) = connection.receive_text().await {
///             connection.send_text(format!("{}: {text}", user.name().unwrap_or("?"))).await?;
///         }
///         Ok(())
///     })
/// }
/// ```
///
/// The route is protected as any other. A page on another site cannot open a
/// socket in the name of its visitor: the origin must be that of the
/// application, or one in `server.cors.allowed_origins`.
///
/// The work knows the user and the tenant of the request, as the route does.
/// When the login runs out, such as a token or a session, the socket is closed:
/// with code 1008 when the work waits for the client, otherwise the connection
/// ends. `server.login_expiry: forget` keeps it open without a user.
pub struct Socket {
    upgrade: WebSocketUpgrade,
    stopped: Stopped,
    max_message: usize,
    context: RequestContext,
}

impl std::fmt::Debug for Socket {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Socket").finish_non_exhaustive()
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Socket {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Response> {
        if !same_site(parts) {
            return Err(Problem::new(403, "wrong_origin")
                .detail("this page may not open a socket here")
                .into_response());
        }
        let stopped = stopped(parts);
        let upgrade = WebSocketUpgrade::from_request_parts(parts, state)
            .await
            .map_err(|_| {
                Problem::new(400, "not_a_web_socket")
                    .detail("open this address as a web socket")
                    .into_response()
            })?;
        Ok(Self {
            upgrade,
            stopped,
            max_message: MAX_MESSAGE,
            context: RequestContext::capture(),
        })
    }
}

/// Programs send no origin, and browsers always do.
fn same_site(parts: &Parts) -> bool {
    let Some(origin) = parts.headers.get(header::ORIGIN) else {
        return true;
    };
    let Ok(origin) = origin.to_str() else {
        return false;
    };
    let runtime = parts.extensions.get::<Arc<AppRuntime>>();
    let allowed = runtime.and_then(|runtime| runtime.get::<AllowedOrigins>());
    if allowed.is_some_and(|allowed| {
        allowed
            .0
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(origin))
    }) {
        return true;
    }
    let host = origin.split_once("://").map(|(_, host)| host);
    let own = host_of(&parts.headers, &parts.uri);
    host.zip(own)
        .is_some_and(|(origin, own)| origin.eq_ignore_ascii_case(&own))
}

/// The name that the client used, without the port that belongs to the scheme.
pub(crate) fn host_of(headers: &HeaderMap, uri: &axum::http::Uri) -> Option<String> {
    let host = headers
        .get(header::HOST)
        .and_then(|host| host.to_str().ok())
        .or_else(|| uri.authority().map(Authority::as_str))?;
    Some(
        host.strip_suffix(":443")
            .or_else(|| host.strip_suffix(":80"))
            .unwrap_or(host)
            .to_owned(),
    )
}

impl Socket {
    /// The largest message in bytes, otherwise 64 KB.
    pub fn max_message(mut self, bytes: usize) -> Self {
        self.max_message = bytes;
        self
    }

    /// Names of protocols on top of the web socket. The first one that the
    /// client knows is used.
    pub fn protocols<I>(mut self, protocols: I) -> Self
    where
        I: IntoIterator,
        I::Item: Into<std::borrow::Cow<'static, str>>,
    {
        self.upgrade = self.upgrade.protocols(protocols);
        self
    }

    /// Answers the request and runs `work` with the open connection. An error
    /// is logged and closes the connection.
    pub fn open<F, Fut>(self, work: F) -> Response
    where
        F: FnOnce(Connection) -> Fut + Send + 'static,
        Fut: Future<Output = Result<(), SocketError>> + Send + 'static,
    {
        let span = tracing::Span::current();
        let stopped = self.stopped;
        let context = self.context;
        self.upgrade
            .max_message_size(self.max_message)
            .on_upgrade(move |socket| {
                let connection = Connection {
                    socket,
                    stopped,
                    expired: context.expiry(),
                    ping: tokio::time::interval_at(tokio::time::Instant::now() + PING, PING),
                    quiet: false,
                    done: false,
                };
                tracing::Instrument::instrument(
                    async move {
                        // The connection says goodbye when the login runs
                        // out; work that does not listen to it ends here.
                        match context.within(work(connection)).await {
                            Ok(Ok(()) | Err(SocketError::Closed)) => {}
                            Ok(Err(error)) => tracing::warn!(%error, "a web socket failed"),
                            Err(Expired) => tracing::debug!("a web socket ended with its login"),
                        }
                    },
                    span,
                )
            })
    }
}

/// Why a [`Connection`] stopped working.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SocketError {
    /// The client has gone, or the application stops.
    #[error("the client has gone")]
    Closed,
    /// A value is not valid JSON, or cannot be written as JSON.
    #[error("a message is not valid: {0}")]
    Message(#[from] serde_json::Error),
    /// Any other error.
    #[error("{0}")]
    Other(#[from] Box<dyn std::error::Error + Send + Sync>),
}

/// An open web socket.
pub struct Connection {
    socket: WebSocket,
    stopped: Stopped,
    /// Resolves when the login that opened the socket runs out.
    expired: Stopped,
    ping: tokio::time::Interval,
    /// Nothing has come since the last question.
    quiet: bool,
    done: bool,
}

impl std::fmt::Debug for Connection {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Connection")
            .field("done", &self.done)
            .finish_non_exhaustive()
    }
}

impl Connection {
    /// The next text or binary message. `None` when the client has gone, or
    /// the application stops, which the client is told.
    pub async fn receive(&mut self) -> Option<Message> {
        while !self.done {
            tokio::select! {
                message = self.socket.recv() => {
                    self.quiet = false;
                    match message {
                        Some(Ok(message @ (Message::Text(_) | Message::Binary(_)))) => {
                            return Some(message);
                        }
                        Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                        Some(Ok(Message::Close(_)) | Err(_)) | None => self.done = true,
                    }
                }
                () = &mut self.stopped => {
                    self.close(1001, "the server is restarting").await;
                }
                () = &mut self.expired => {
                    self.close(1008, "the login has expired").await;
                }
                _ = self.ping.tick() => {
                    let ping = Message::Ping(Default::default());
                    if self.quiet || self.socket.send(ping).await.is_err() {
                        self.done = true;
                    }
                    self.quiet = true;
                }
            }
        }
        None
    }

    /// The next text. Binary messages are left out.
    pub async fn receive_text(&mut self) -> Option<String> {
        loop {
            if let Message::Text(text) = self.receive().await? {
                return Some(text.as_str().to_owned());
            }
        }
    }

    /// The next message as a type.
    pub async fn receive_json<T: DeserializeOwned>(&mut self) -> Option<Result<T, SocketError>> {
        let message = self.receive().await?;
        Some(serde_json::from_slice(&message.into_data()).map_err(SocketError::from))
    }

    /// Sends a message.
    pub async fn send(&mut self, message: Message) -> Result<(), SocketError> {
        if self.done {
            return Err(SocketError::Closed);
        }
        // Work that only sends learns here that the application stops.
        if self.stopped.as_mut().now_or_never().is_some() {
            self.close(1001, "the server is restarting").await;
            return Err(SocketError::Closed);
        }
        if self.expired.as_mut().now_or_never().is_some() {
            self.close(1008, "the login has expired").await;
            return Err(SocketError::Closed);
        }
        self.socket.send(message).await.map_err(|_| {
            self.done = true;
            SocketError::Closed
        })
    }

    /// Sends a text.
    pub async fn send_text(&mut self, text: impl Into<String>) -> Result<(), SocketError> {
        self.send(Message::Text(text.into().into())).await
    }

    /// Sends a value as JSON.
    pub async fn send_json<T: Serialize>(&mut self, value: &T) -> Result<(), SocketError> {
        self.send_text(serde_json::to_string(value)?).await
    }

    /// Says goodbye with a code from RFC 6455, such as 1000.
    pub async fn close(&mut self, code: u16, reason: &str) {
        if !std::mem::replace(&mut self.done, true) {
            let frame = ws::CloseFrame {
                code,
                reason: reason.into(),
            };
            let _ = self.socket.send(Message::Close(Some(frame))).await;
        }
    }
}

/// Events that the server sends to a browser's `EventSource`.
///
/// ```ignore
/// /// The prices from now on.
/// #[get("/prices")]
/// #[authenticated]
/// async fn prices(live: LiveEvents<Price>, prices: Arc<Prices>) -> Response {
///     let mut changes = prices.subscribe();
///     live.run(|sender| async move {
///         while let Ok(price) = changes.recv().await {
///             sender.send_json("price", &price).await?;
///         }
///         Ok(())
///     })
/// }
/// ```
///
/// With a type, every event has that type as JSON, and the description of the
/// API says so when `openapi.spec` is `3.2`. `LiveEvents` without one sends any
/// [`Event`], also from a stream with [`LiveEvents::send`].
///
/// A comment is sent every 15 seconds, so proxies keep the connection.
///
/// The work knows the user and the tenant of the request, as the route does.
/// The events end when the login runs out, such as a token or a session, unless
/// `server.login_expiry` is `forget`.
pub struct LiveEvents<T = AnyEvent> {
    stopped: Stopped,
    context: RequestContext,
    kind: PhantomData<fn(T)>,
}

/// The events of [`LiveEvents`] without a type: each can be different.
#[derive(Debug, Clone, Copy)]
pub enum AnyEvent {}

impl<T> std::fmt::Debug for LiveEvents<T> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("LiveEvents").finish_non_exhaustive()
    }
}

pub use axum::response::sse::Event;

impl<S: Send + Sync, T> FromRequestParts<S> for LiveEvents<T> {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        Ok(Self {
            stopped: stopped(parts),
            context: RequestContext::capture(),
            kind: PhantomData,
        })
    }
}

impl LiveEvents {
    /// Sends each event until the stream ends, the client goes or the
    /// application stops.
    pub fn send<T, E>(self, events: T) -> Response
    where
        T: Stream<Item = Result<Event, E>> + Send + 'static,
        E: Into<Box<dyn std::error::Error + Send + Sync>> + 'static,
    {
        answer(self.stopped, self.context, events)
    }
}

impl<T> LiveEvents<T> {
    /// Runs `work`, which sends events with [`Sender::send_json`].
    pub fn run<F, Fut>(self, work: F) -> Response
    where
        F: FnOnce(Sender<T>) -> Fut + Send + 'static,
        Fut: Future<Output = Result<(), SocketError>> + Send + 'static,
    {
        let (events, receiver) = tokio::sync::mpsc::channel(16);
        let work = work(Sender {
            events,
            kind: PhantomData,
        });
        let running = Running {
            work: Some(Box::pin(work)),
            receiver,
        };
        answer(self.stopped, self.context, running)
    }
}

fn answer<T, E>(stopped: Stopped, context: RequestContext, events: T) -> Response
where
    T: Stream<Item = Result<Event, E>> + Send + 'static,
    E: Into<Box<dyn std::error::Error + Send + Sync>> + 'static,
{
    Sse::new(UntilStopped {
        events: context.within(events),
        stopped,
    })
    .keep_alive(KeepAlive::default())
    .into_response()
}

/// Sends events to one client.
pub struct Sender<T = AnyEvent> {
    events: tokio::sync::mpsc::Sender<Event>,
    kind: PhantomData<fn(T)>,
}

impl<T> std::fmt::Debug for Sender<T> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Sender").finish_non_exhaustive()
    }
}

impl<T> Clone for Sender<T> {
    fn clone(&self) -> Self {
        Self {
            events: self.events.clone(),
            kind: PhantomData,
        }
    }
}

impl<T> Sender<T> {
    async fn event(&self, event: Event) -> Result<(), SocketError> {
        let sent = self.events.send(event).await;
        sent.map_err(|_| SocketError::Closed)
    }

    async fn json(&self, name: &str, value: &impl Serialize) -> Result<(), SocketError> {
        let data = serde_json::to_string(value)?;
        self.event(Event::default().event(name).data(data)).await
    }
}

impl Sender {
    /// Waits when the client is slow. An error means that it has gone.
    pub async fn send(&self, event: Event) -> Result<(), SocketError> {
        self.event(event).await
    }

    /// An event with a name and a value as JSON.
    pub async fn send_json<V: Serialize>(&self, name: &str, value: &V) -> Result<(), SocketError> {
        self.json(name, value).await
    }
}

impl<T: Serialize> Sender<T> {
    /// An event with a name and the value as JSON. It waits when the client is
    /// slow. An error means that the client has gone.
    pub async fn send_json(&self, name: &str, value: &T) -> Result<(), SocketError> {
        self.json(name, value).await
    }
}

#[cfg(feature = "openapi")]
mod descriptions {
    use scafra_openapi::{schemars::JsonSchema, ApiInput, Operation};

    use super::{AnyEvent, LiveEvents};

    impl<T: JsonSchema> ApiInput for LiveEvents<T> {
        fn describe_input(operation: &mut Operation<'_>) {
            operation.event_response::<T>();
        }
    }

    impl ApiInput for LiveEvents<AnyEvent> {
        fn describe_input(operation: &mut Operation<'_>) {
            operation.any_event_response();
        }
    }
}

type Work = Pin<Box<dyn Future<Output = Result<(), SocketError>> + Send>>;

/// The work runs as part of the response, so it ends with it.
struct Running {
    work: Option<Work>,
    receiver: tokio::sync::mpsc::Receiver<sse::Event>,
}

impl Stream for Running {
    type Item = Result<Event, SocketError>;

    fn poll_next(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if let Some(work) = &mut self.work {
            if let Poll::Ready(result) = work.as_mut().poll(context) {
                self.work = None;
                if let Err(error) = result {
                    if !matches!(error, SocketError::Closed) {
                        tracing::warn!(%error, "a stream of events failed");
                    }
                }
            }
        }
        // The channel closes when the work has dropped its sender.
        self.receiver.poll_recv(context).map(|event| event.map(Ok))
    }
}

/// The events end when the application stops, or the login runs out.
struct UntilStopped<T> {
    events: Within<T>,
    stopped: Stopped,
}

impl<T: Stream> Stream for UntilStopped<T> {
    type Item = T::Item;

    fn poll_next(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<T::Item>> {
        if self.stopped.as_mut().poll(context).is_ready() {
            return Poll::Ready(None);
        }
        match self.events.poll_with(context, Stream::poll_next) {
            Poll::Ready(Ok(event)) => Poll::Ready(event),
            Poll::Ready(Err(Expired)) => Poll::Ready(None),
            Poll::Pending => Poll::Pending,
        }
    }
}
