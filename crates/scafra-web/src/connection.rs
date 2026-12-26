//! Managed Hyper connections, bounded admission and transport inactivity.
use crate::{ServerError, ServerOutcome, WebError};
use axum::{extract::ConnectInfo, http::Request, Router};
use hyper::body::Incoming;
use hyper_util::{
    rt::{TokioIo, TokioTimer},
    server::conn::auto::Builder,
    service::TowerToHyperService,
};
use scafra_foundation::{PeerCertificate, ShutdownPolicy, ShutdownReason};
use std::{
    future::Future,
    io,
    pin::Pin,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    task::{Context, Poll},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::{TcpListener, TcpStream},
    sync::{watch, OwnedSemaphorePermit, Semaphore},
    task::JoinSet,
    time::Instant,
};

/// Connection controls owned by the managed server, not router middleware.
#[derive(Debug, Clone)]
pub struct ConnectionOptions {
    /// HTTP/1 deadline to complete request headers.
    pub header_read_timeout: Duration,
    /// Maximum interval without successful transport read/write progress.
    pub idle_timeout: Duration,
    /// How many clients can be connected.
    pub max_connections: usize,
    /// HTTP/1 parser buffer ceiling; HTTP/2 maximum decoded header list bytes.
    pub max_header_bytes: usize,
    /// Whether a connection is used for several requests.
    pub http1_keep_alive: bool,
    /// How many headers a request can have.
    pub http1_max_headers: usize,
    /// How many requests can run in one connection.
    pub http2_max_concurrent_streams: u32,
    /// Answers with HTTPS only.
    #[cfg(feature = "tls")]
    pub tls: Option<crate::tls::Tls>,
}
impl Default for ConnectionOptions {
    fn default() -> Self {
        Self {
            header_read_timeout: Duration::from_secs(10),
            idle_timeout: Duration::from_secs(60),
            max_connections: 1024,
            max_header_bytes: 32768,
            http1_keep_alive: true,
            http1_max_headers: 100,
            http2_max_concurrent_streams: 200,
            #[cfg(feature = "tls")]
            tls: None,
        }
    }
}
impl ConnectionOptions {
    /// Whether the numbers can be used.
    pub fn validate(&self) -> Result<(), WebError> {
        if self.header_read_timeout.is_zero()
            || self.header_read_timeout > Duration::from_secs(3600)
            || self.idle_timeout.is_zero()
            || self.idle_timeout > Duration::from_secs(86400)
            || !(1..=1_000_000).contains(&self.max_connections)
            || !(8192..=1_048_576).contains(&self.max_header_bytes)
            || !(1..=1000).contains(&self.http1_max_headers)
            || !(1..=10000).contains(&self.http2_max_concurrent_streams)
        {
            return Err(WebError::Server(io::Error::new(io::ErrorKind::InvalidInput,
                "invalid connection options: header deadline 0<duration<=1h, inactivity 0<duration<=1d, connections 1..1000000, header bytes 8192..1048576, HTTP/1 header fields 1..1000, HTTP/2 streams 1..10000")));
        }
        Ok(())
    }
}

struct Activity {
    start: Instant,
    last_progress_nanos: AtomicU64,
}
impl Activity {
    fn progress(&self) {
        let elapsed = self.start.elapsed().as_nanos().min(u64::MAX as u128) as u64;
        self.last_progress_nanos.store(elapsed, Ordering::Relaxed);
    }
    async fn expired(&self, idle: Duration) {
        loop {
            let last =
                self.start + Duration::from_nanos(self.last_progress_nanos.load(Ordering::Relaxed));
            let deadline = last + idle;
            if Instant::now() >= deadline {
                return;
            }
            tokio::time::sleep_until(deadline).await;
        }
    }
}
/// A connection, with or without encryption.
trait Transport: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Transport for T {}

/// `None` when the client does not speak TLS, has no certificate that it needs,
/// or is too slow.
#[allow(unused_variables)]
async fn secured(
    stream: TcpStream,
    options: &ConnectionOptions,
) -> Option<(Box<dyn Transport>, Option<PeerCertificate>)> {
    #[cfg(feature = "tls")]
    if let Some(tls) = &options.tls {
        let accepted = tls.acceptor().accept(stream);
        let accepted = tokio::time::timeout(options.header_read_timeout, accepted).await;
        let stream = accepted.ok()?.ok()?;
        let certificate = crate::tls::certificate_of(stream.get_ref().1);
        return Some((Box::new(stream), certificate));
    }
    Some((Box::new(stream), None))
}

/// Gives each request of a connection what is known about the client.
#[derive(Clone)]
struct Connected {
    router: Router,
    address: std::net::SocketAddr,
    certificate: Option<PeerCertificate>,
}

impl tower::Service<Request<Incoming>> for Connected {
    type Response = <Router as tower::Service<Request<Incoming>>>::Response;
    type Error = <Router as tower::Service<Request<Incoming>>>::Error;
    type Future = <Router as tower::Service<Request<Incoming>>>::Future;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        tower::Service::<Request<Incoming>>::poll_ready(&mut self.router, cx)
    }

    fn call(&mut self, mut request: Request<Incoming>) -> Self::Future {
        let extensions = request.extensions_mut();
        extensions.insert(ConnectInfo(self.address));
        if let Some(certificate) = &self.certificate {
            extensions.insert(certificate.clone());
        }
        self.router.call(request)
    }
}

struct IdleIo {
    stream: Box<dyn Transport>,
    activity: Arc<Activity>,
    // Hyper transfers IO on upgrade; retain admission ownership until the
    // upgraded socket is actually released by the application.
    _permit: OwnedSemaphorePermit,
}

impl AsyncRead for IdleIo {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        let result = Pin::new(&mut self.stream).poll_read(cx, buf);
        if matches!(result, Poll::Ready(Ok(()))) && buf.filled().len() > before {
            self.activity.progress();
        }
        result
    }
}
impl AsyncWrite for IdleIo {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let result = Pin::new(&mut self.stream).poll_write(cx, buf);
        if matches!(result, Poll::Ready(Ok(n)) if n > 0) {
            self.activity.progress();
        }
        result
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConnectionCommand {
    Running,
    Drain,
    Force,
}

// Hyper executes HTTP/2 stream futures independently of the connection driver.
// Track them in a connection-local scope so resource cleanup cannot race a
// still-running handler after a forced drain. HTTP/1 handlers are polled by the
// driver itself. Completed tasks are reaped on each spawn to bound bookkeeping.
#[derive(Clone)]
struct ConnectionExecutor {
    tasks: Arc<Mutex<Option<JoinSet<()>>>>,
}
impl<F> hyper::rt::Executor<F> for ConnectionExecutor
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    fn execute(&self, future: F) {
        let mut scope = self
            .tasks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(tasks) = scope.as_mut() {
            while tasks.try_join_next().is_some() {}
            tasks.spawn(async move {
                let _ = future.await;
            });
        }
        // A closed scope drops the future instead of detaching new work.
    }
}
struct ConnectionTasks(ConnectionExecutor);
impl ConnectionTasks {
    fn new() -> Self {
        Self(ConnectionExecutor {
            tasks: Arc::new(Mutex::new(Some(JoinSet::new()))),
        })
    }
    async fn shutdown(self) {
        let tasks = self
            .0
            .tasks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(mut tasks) = tasks {
            tasks.shutdown().await;
        }
    }
}
impl Drop for ConnectionTasks {
    fn drop(&mut self) {
        if let Some(tasks) = self
            .0
            .tasks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_mut()
        {
            tasks.abort_all();
        }
    }
}

/// Tells clients that they can use HTTP/3 the next time.
#[cfg(feature = "http3")]
fn advertised(router: Router, place: Option<axum::http::HeaderValue>) -> Router {
    router.layer(axum::middleware::map_response(
        move |mut response: axum::response::Response| {
            let place = place.clone();
            async move {
                if let Some(place) = place {
                    response
                        .headers_mut()
                        .insert(axum::http::header::ALT_SVC, place);
                }
                response
            }
        },
    ))
}

pub(crate) async fn serve<F>(
    listener: TcpListener,
    router: Router,
    shutdown: F,
    policy: ShutdownPolicy,
    options: ConnectionOptions,
) -> Result<ServerOutcome, ServerError>
where
    F: Future<Output = Result<ShutdownReason, WebError>> + Send + 'static,
{
    options.validate()?;
    let (drain, _) = watch::channel(ConnectionCommand::Running);
    #[cfg(feature = "tls")]
    let _certificates = options.tls.clone().map(|tls| {
        let mut following = JoinSet::new();
        following.spawn(tls.follow_files());
        following
    });
    let mut connections = JoinSet::new();
    tokio::pin!(shutdown);
    let capacity = Arc::new(Semaphore::new(options.max_connections));
    #[cfg(feature = "http3")]
    let router = match options
        .tls
        .as_ref()
        .and_then(|tls| Some((tls, tls.http3()?)))
    {
        Some((tls, http3)) => {
            let address = listener.local_addr().map_err(WebError::Server)?;
            connections.spawn(crate::http3::serve(
                crate::http3::listen(address)?,
                tls.clone(),
                router.clone(),
                Arc::clone(&capacity),
                options.clone(),
                drain.subscribe(),
            ));
            let port = http3.public_port.unwrap_or(address.port());
            advertised(router, crate::http3::advertisement(port))
        }
        None => router,
    };
    let mut accept_ready = Instant::now();
    let trigger = loop {
        tokio::select! {
            biased;
            trigger = &mut shutdown => break trigger,
            _ = connections.join_next(), if !connections.is_empty() => {},
            accepted = async {
                tokio::time::sleep_until(accept_ready).await;
                let permit = Arc::clone(&capacity).acquire_owned().await.map_err(|_| io::Error::other("connection capacity unavailable"))?;
                listener.accept().await.map(|accepted| (accepted, permit))
            }, if connections.len() <= options.max_connections => {
                let ((stream, address), permit) = match accepted {
                    Ok(accepted) => accepted,
                    Err(_) => {
                        // Peer aborts and descriptor exhaustion are recoverable.
                        // Back off without blocking shutdown or active connections.
                        scafra_foundation::warn!(error_kind = "listener_accept", "connection acceptance failed; retrying");
                        accept_ready = Instant::now() + Duration::from_secs(1);
                        continue;
                    }
                };
                let router = router.clone();
                let options = options.clone();
                let mut shutdown = drain.subscribe();
                connections.spawn(async move {
                    let stream = tokio::select! {
                        biased;
                        _ = shutdown.changed() => return,
                        stream = secured(stream, &options) => stream,
                    };
                    let Some((stream, certificate)) = stream else { return };
                    let service = TowerToHyperService::new(Connected { router, address, certificate });
                    let tasks = ConnectionTasks::new();
                    let mut builder = Builder::new(tasks.0.clone());
                    builder.http1().timer(TokioTimer::new())
                        .header_read_timeout(options.header_read_timeout)
                        .max_buf_size(options.max_header_bytes)
                        .keep_alive(options.http1_keep_alive)
                        .max_headers(options.http1_max_headers);
                    builder.http2().max_header_list_size(options.max_header_bytes as u32)
                        .max_concurrent_streams(options.http2_max_concurrent_streams);
                    let activity = Arc::new(Activity { start: Instant::now(), last_progress_nanos: AtomicU64::new(0) });
                    {
                        let connection = builder.serve_connection_with_upgrades(
                            TokioIo::new(IdleIo { stream, activity: Arc::clone(&activity), _permit: permit }), service);
                        tokio::pin!(connection);
                        tokio::select! {
                            biased;
                            _ = activity.expired(options.idle_timeout) => {},
                            command = shutdown.changed() => {
                                if command.is_ok() && *shutdown.borrow() == ConnectionCommand::Drain {
                                    connection.as_mut().graceful_shutdown();
                                    tokio::select! {
                                        biased;
                                        _ = shutdown.changed() => {},
                                        _ = activity.expired(options.idle_timeout) => {},
                                        _ = &mut connection => {},
                                    }
                                }
                            }
                            _ = &mut connection => {}
                        }
                    } // Drop the driver before closing its HTTP/2 task scope.
                    tasks.shutdown().await;
                    // Transport/parser errors are connection-local and never
                    // formatted: peer data and URIs can contain credentials.
                });
            }
        }
    };
    drop(listener);
    let reason = trigger
        .as_ref()
        .copied()
        .unwrap_or(ShutdownReason::RuntimeFailure);
    let _ = drain.send(ConnectionCommand::Drain);
    let sockets = Arc::clone(&capacity);
    let all = u32::try_from(options.max_connections).unwrap_or(u32::MAX);
    let drain_connections = async {
        while connections.join_next().await.is_some() {}
        // Web sockets have left their connection. They still have its permit.
        let _ = sockets.acquire_many(all).await;
    };
    if policy.force_after_grace() {
        if tokio::time::timeout(policy.grace_period(), drain_connections)
            .await
            .is_err()
        {
            if connections.is_empty() {
                scafra_foundation::warn!("web sockets were open when the application stopped");
                return trigger
                    .map(|reason| ServerOutcome { reason })
                    .map_err(ServerError::from);
            }
            let _ = drain.send(ConnectionCommand::Force);
            while connections.join_next().await.is_some() {}
            return Err(ServerError::GracefulShutdownTimeout { reason, policy });
        }
    } else {
        drain_connections.await;
    }
    trigger
        .map(|reason| ServerOutcome { reason })
        .map_err(ServerError::from)
}
