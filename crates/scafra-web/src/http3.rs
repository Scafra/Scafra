//! HTTP/3 beside HTTP/1 and HTTP/2, on the same port number over UDP.
//!
//! An experiment: the library for the protocol has not reached 1.0. A request
//! goes through the same router and the same checks as every other one.
//! WebSockets stay on HTTP/1, and nothing is accepted before the handshake has
//! finished, because such a request can be sent again by somebody else.

use std::{
    net::{SocketAddr, UdpSocket},
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};

use axum::{
    body::{Body, Bytes},
    extract::ConnectInfo,
    http::{header, HeaderMap, HeaderName, HeaderValue, Request, Response, StatusCode, Version},
    Router,
};
use bytes::Buf;
use h3::server::{RequestResolver, RequestStream};
use h3_quinn::{RecvStream, SendStream};
use http_body::Frame;
use http_body_util::BodyExt;
use quinn::{
    crypto::rustls::QuicServerConfig, Endpoint, EndpointConfig, IdleTimeout, TransportConfig,
    VarInt,
};
use scafra_foundation::PeerCertificate;
use tokio::{
    sync::{watch, OwnedSemaphorePermit, Semaphore},
    task::JoinSet,
};
use tokio_rustls::rustls::{pki_types::CertificateDer, ServerConfig};
use tower::ServiceExt;

use crate::{
    connection::{ConnectionCommand, ConnectionOptions},
    tls::Tls,
    WebError,
};

type Resolver = RequestResolver<h3_quinn::Connection, Bytes>;
type Failure = Box<dyn std::error::Error + Send + Sync>;

/// Headers about a connection. In HTTP/3 they make a request invalid, because
/// two servers could read it in two ways.
const FORBIDDEN: [HeaderName; 5] = [
    header::CONNECTION,
    header::TRANSFER_ENCODING,
    header::UPGRADE,
    HeaderName::from_static("keep-alive"),
    HeaderName::from_static("proxy-connection"),
];

/// The header that tells a browser about the port.
pub(crate) fn advertisement(port: u16) -> Option<HeaderValue> {
    HeaderValue::try_from(format!("h3=\":{port}\"; ma=86400")).ok()
}

/// Opens the port.
pub(crate) fn listen(address: SocketAddr) -> Result<Endpoint, WebError> {
    let socket = UdpSocket::bind(address).map_err(WebError::Server)?;
    let runtime = Arc::new(quinn::TokioRuntime);
    Endpoint::new(EndpointConfig::default(), None, socket, runtime).map_err(WebError::Server)
}

fn configure(
    crypto: Arc<ServerConfig>,
    options: &ConnectionOptions,
) -> Option<quinn::ServerConfig> {
    let crypto = QuicServerConfig::try_from(crypto).ok()?;
    let mut transport = TransportConfig::default();
    transport
        .max_idle_timeout(Some(
            IdleTimeout::try_from(options.idle_timeout).unwrap_or(VarInt::MAX.into()),
        ))
        .max_concurrent_bidi_streams(options.http2_max_concurrent_streams.into())
        // One for control, and two for the compression of headers.
        .max_concurrent_uni_streams(8_u32.into())
        .datagram_receive_buffer_size(None);
    let mut config = quinn::ServerConfig::with_crypto(Arc::new(crypto));
    config.transport_config(Arc::new(transport));
    Some(config)
}

/// Accepts connections until the server stops. The connections count together
/// with the others.
pub(crate) async fn serve(
    endpoint: Endpoint,
    tls: Tls,
    router: Router,
    capacity: Arc<Semaphore>,
    options: ConnectionOptions,
    mut shutdown: watch::Receiver<ConnectionCommand>,
) {
    let mut connections = JoinSet::new();
    let mut certificate = tls.for_quic();
    endpoint.set_server_config(configure(Arc::clone(&certificate), &options));
    let mut renewal = tokio::time::interval(std::time::Duration::from_secs(1));
    loop {
        let incoming = tokio::select! {
            biased;
            _ = shutdown.changed() => break,
            _ = connections.join_next(), if !connections.is_empty() => continue,
            _ = renewal.tick() => {
                let now = tls.for_quic();
                if !Arc::ptr_eq(&now, &certificate) {
                    certificate = now;
                    endpoint.set_server_config(configure(Arc::clone(&certificate), &options));
                }
                continue;
            }
            incoming = endpoint.accept() => incoming,
        };
        let Some(incoming) = incoming else { break };
        let Ok(permit) = Arc::clone(&capacity).try_acquire_owned() else {
            incoming.refuse();
            continue;
        };
        // An address can be written by anybody. When many connections are open,
        // a client has to show that it gets what is sent there.
        let is_busy = capacity.available_permits() < options.max_connections / 2;
        if is_busy && !incoming.remote_address_validated() {
            let _ = incoming.retry();
            continue;
        }
        let Ok(connecting) = incoming.accept() else {
            continue;
        };
        let (router, options) = (router.clone(), options.clone());
        let shutdown = shutdown.clone();
        connections.spawn(async move {
            let connected = tokio::time::timeout(options.header_read_timeout, connecting).await;
            if let Ok(Ok(connection)) = connected {
                converse(connection, router, options, shutdown, permit).await;
            }
        });
    }
    while connections.join_next().await.is_some() {}
    endpoint.close(VarInt::from_u32(0x100), b"");
    // The last packets are on their way.
    let _ = tokio::time::timeout(std::time::Duration::from_secs(1), endpoint.wait_idle()).await;
}

async fn converse(
    connection: quinn::Connection,
    router: Router,
    options: ConnectionOptions,
    mut shutdown: watch::Receiver<ConnectionCommand>,
    _permit: OwnedSemaphorePermit,
) {
    let certificate = connection
        .peer_identity()
        .and_then(|identity| identity.downcast::<Vec<CertificateDer<'static>>>().ok())
        .and_then(|shown| crate::tls::names(shown.first()?));
    let mut server = h3::server::builder();
    server.max_field_section_size(options.max_header_bytes as u64);
    let server = server.build::<_, Bytes>(h3_quinn::Connection::new(connection.clone()));
    let Ok(Ok(mut server)) = tokio::time::timeout(options.header_read_timeout, server).await else {
        return;
    };
    // Dropped with the connection, and with them what the routes still do.
    let mut requests = JoinSet::new();
    let mut is_draining = false;
    loop {
        let accepted = tokio::select! {
            biased;
            _ = shutdown.changed(), if !is_draining => {
                is_draining = true;
                if *shutdown.borrow() == ConnectionCommand::Force || server.shutdown(0).await.is_err() {
                    return;
                }
                continue;
            }
            _ = requests.join_next(), if !requests.is_empty() => {
                if is_draining && requests.is_empty() {
                    break;
                }
                continue;
            }
            _ = std::future::ready(()), if is_draining && requests.is_empty() => break,
            accepted = server.accept() => accepted,
        };
        // Errors belong to this connection, and can hold what the client sent.
        let Ok(Some(resolver)) = accepted else { break };
        let answer = answer(
            resolver,
            router.clone(),
            connection.remote_address(),
            certificate.clone(),
            options.header_read_timeout,
        );
        requests.spawn(async move {
            let _ = answer.await;
        });
    }
    let force = async {
        while *shutdown.borrow_and_update() != ConnectionCommand::Force {
            if shutdown.changed().await.is_err() {
                return;
            }
        }
    };
    tokio::select! {
        () = force => {}
        _ = connection.closed() => {}
        () = async { while requests.join_next().await.is_some() {} } => {}
    }
}

async fn answer(
    resolver: Resolver,
    router: Router,
    address: SocketAddr,
    certificate: Option<PeerCertificate>,
    limit: std::time::Duration,
) -> Result<(), Failure> {
    let (request, stream) = tokio::time::timeout(limit, resolver.resolve_request()).await??;
    let (mut sender, receiver) = stream.split();
    let (mut parts, ()) = request.into_parts();
    let has_forbidden = FORBIDDEN
        .iter()
        .any(|name| parts.headers.contains_key(name));
    let length = match declared(&parts.headers) {
        Ok(length) if !has_forbidden => length,
        _ => {
            let refused = Response::builder()
                .status(StatusCode::BAD_REQUEST)
                .body(())?;
            sender.send_response(refused).await?;
            return Ok(sender.finish().await?);
        }
    };
    parts.version = Version::HTTP_3;
    parts.extensions.insert(ConnectInfo(address));
    if let Some(certificate) = certificate {
        parts.extensions.insert(certificate);
    }
    let body = Body::new(Received {
        stream: receiver,
        declared: length,
        read: 0,
        is_done: false,
    });
    let Ok(response) = router.oneshot(Request::from_parts(parts, body)).await;
    send(&mut sender, response).await
}

/// What `content-length` says. Two different values are an error.
fn declared(headers: &HeaderMap) -> Result<Option<u64>, ()> {
    let mut length = None;
    for value in headers.get_all(header::CONTENT_LENGTH) {
        let value = value.to_str().map_err(drop)?;
        if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(());
        }
        let value = value.parse::<u64>().map_err(drop)?;
        if length.is_some_and(|length| length != value) {
            return Err(());
        }
        length = Some(value);
    }
    Ok(length)
}

async fn send(
    sender: &mut RequestStream<SendStream<Bytes>, Bytes>,
    response: Response<Body>,
) -> Result<(), Failure> {
    let (mut parts, mut body) = response.into_parts();
    for name in &FORBIDDEN {
        parts.headers.remove(name);
    }
    let headers = &mut parts.headers;
    let has_body = !parts.status.is_informational() && parts.status != StatusCode::NO_CONTENT;
    if let (Some(length), true) = (http_body::Body::size_hint(&body).exact(), has_body) {
        headers
            .entry(header::CONTENT_LENGTH)
            .or_insert_with(|| length.into());
    }
    if !headers.contains_key(header::DATE) {
        let now = httpdate::fmt_http_date(std::time::SystemTime::now());
        headers.insert(header::DATE, HeaderValue::try_from(now)?);
    }
    sender
        .send_response(Response::from_parts(parts, ()))
        .await?;
    while let Some(frame) = body.frame().await {
        let frame = match frame {
            Ok(frame) => frame,
            Err(error) => {
                // The client must not believe that this was everything.
                sender.stop_stream(h3::error::Code::H3_INTERNAL_ERROR);
                return Err(error.into());
            }
        };
        match frame.into_data() {
            Ok(data) if data.is_empty() => {}
            Ok(data) => sender.send_data(data).await?,
            Err(frame) => {
                if let Ok(trailers) = frame.into_trailers() {
                    sender.send_trailers(trailers).await?;
                    break;
                }
            }
        }
    }
    Ok(sender.finish().await?)
}

/// The body of a request, while it arrives.
struct Received {
    stream: RequestStream<RecvStream, Bytes>,
    declared: Option<u64>,
    read: u64,
    is_done: bool,
}

impl http_body::Body for Received {
    type Data = Bytes;
    type Error = Failure;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Failure>>> {
        if self.is_done {
            return Poll::Ready(None);
        }
        let received = match self.stream.poll_recv_data(cx) {
            Poll::Pending => return Poll::Pending,
            Poll::Ready(received) => received,
        };
        Poll::Ready(match received {
            Ok(Some(mut data)) => {
                let data = data.copy_to_bytes(data.remaining());
                self.read += data.len() as u64;
                if self.declared.is_some_and(|length| self.read > length) {
                    self.is_done = true;
                    Some(Err("the body is longer than its content-length".into()))
                } else {
                    Some(Ok(Frame::data(data)))
                }
            }
            Ok(None) => {
                self.is_done = true;
                let is_short = self.declared.is_some_and(|length| self.read < length);
                is_short.then(|| Err("the body is shorter than its content-length".into()))
            }
            Err(error) => {
                self.is_done = true;
                Some(Err(error.into()))
            }
        })
    }

    fn is_end_stream(&self) -> bool {
        self.is_done
    }

    fn size_hint(&self) -> http_body::SizeHint {
        let left = self.declared.map(|length| length.saturating_sub(self.read));
        left.map_or_else(
            http_body::SizeHint::default,
            http_body::SizeHint::with_exact,
        )
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use axum::routing::{get, post};
    use quinn::crypto::rustls::QuicClientConfig;
    use scafra_foundation::{ShutdownPolicy, ShutdownReason};
    use tokio::net::TcpListener;
    use tokio_rustls::rustls::{ClientConfig, RootCertStore};

    use super::*;
    use crate::tls::{Http3Options, TlsOptions};

    type Sender = h3::client::SendRequest<h3_quinn::OpenStreams, Bytes>;

    async fn connect(address: SocketAddr, trusted: &CertificateDer<'static>) -> (Endpoint, Sender) {
        let mut roots = RootCertStore::empty();
        roots.add(trusted.clone()).unwrap();
        let provider = crate::tls::cryptography();
        let mut crypto = ClientConfig::builder_with_provider(Arc::new(provider))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        crypto.alpn_protocols = vec![b"h3".to_vec()];
        let crypto = QuicClientConfig::try_from(crypto).unwrap();
        let mut endpoint = Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
        endpoint.set_default_client_config(quinn::ClientConfig::new(Arc::new(crypto)));
        let connection = endpoint.connect(address, "localhost").unwrap();
        let connection = h3_quinn::Connection::new(connection.await.unwrap());
        let (mut driver, sender) = h3::client::new(connection).await.unwrap();
        tokio::spawn(async move { std::future::poll_fn(|cx| driver.poll_close(cx)).await });
        (endpoint, sender)
    }

    /// The status, the headers and the body, or nothing when it was cut off.
    async fn ask(
        sender: &mut Sender,
        request: axum::http::request::Builder,
        body: &[u8],
    ) -> Option<(StatusCode, HeaderMap, String)> {
        let request = request.body(()).unwrap();
        let mut stream = sender.send_request(request).await.ok()?;
        if !body.is_empty() {
            let _ = stream.send_data(Bytes::copy_from_slice(body)).await;
        }
        let _ = stream.finish().await;
        let answer = stream.recv_response().await.ok()?;
        let mut text = Vec::new();
        while let Some(mut data) = stream.recv_data().await.ok()? {
            text.extend_from_slice(&data.copy_to_bytes(data.remaining()));
        }
        let text = String::from_utf8(text).unwrap();
        Some((answer.status(), answer.headers().clone(), text))
    }

    #[tokio::test]
    async fn requests_over_http3_go_through_the_same_router() {
        let directory = std::env::temp_dir().join(format!("scafra-http3-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let made = rcgen::generate_simple_self_signed(["localhost".to_owned()]).unwrap();
        let options = TlsOptions {
            certificate: directory.join("server.crt"),
            key: directory.join("server.key"),
            clients: None,
            http3: Some(Http3Options::default()),
            reload: Duration::from_secs(60),
        };
        std::fs::write(&options.key, made.signing_key.serialize_pem()).unwrap();
        std::fs::write(&options.certificate, made.cert.pem()).unwrap();
        let router = Router::new()
            .route(
                "/who",
                get(|request: Request<Body>| async move {
                    let ConnectInfo(address) = request.extensions().get().copied().unwrap();
                    let address: SocketAddr = address;
                    format!("{:?} {}", request.version(), address.ip())
                }),
            )
            .route("/echo", post(|body: Bytes| async move { body }))
            .route(
                "/broken",
                get(|| async {
                    let parts = [Ok(Bytes::from("half")), Err(std::io::Error::other("gone"))];
                    Body::from_stream(futures_util::stream::iter(parts))
                }),
            )
            .route(
                "/slow",
                get(|| async {
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    "finished"
                }),
            );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(crate::connection::serve(
            listener,
            router,
            async move {
                let _ = stopped.await;
                Ok(ShutdownReason::ApplicationRequest)
            },
            ShutdownPolicy::new(Duration::from_secs(5), true),
            ConnectionOptions {
                tls: Some(Tls::open(options).unwrap()),
                ..ConnectionOptions::default()
            },
            Default::default(),
        ));
        tokio::time::sleep(Duration::from_millis(50)).await;
        let (_endpoint, mut sender) = connect(address, made.cert.der()).await;
        let url = |path: &str| Request::builder().uri(format!("https://localhost{path}"));

        let (status, headers, text) = ask(&mut sender, url("/who"), b"").await.unwrap();
        assert_eq!(
            (status, text.as_str()),
            (StatusCode::OK, "HTTP/3.0 127.0.0.1")
        );
        assert_eq!(headers["content-length"], "18");
        assert!(headers.contains_key("date"));

        let large = "scafra ".repeat(100_000);
        let request = url("/echo").method("POST");
        let (_, _, text) = ask(&mut sender, request, large.as_bytes()).await.unwrap();
        assert!(text == large);

        // Two servers could read such a request in two ways.
        for (name, value) in [("transfer-encoding", "chunked"), ("content-length", "3x")] {
            let request = url("/echo").method("POST").header(name, value);
            let answer = ask(&mut sender, request, b"abc").await;
            assert!(answer.is_none_or(|(status, ..)| status == StatusCode::BAD_REQUEST));
        }
        for length in ["2", "4"] {
            let request = url("/echo").method("POST");
            let request = request.header("content-length", length);
            let answer = ask(&mut sender, request, b"abc").await;
            assert!(answer.is_none_or(|(status, ..)| status.is_client_error()));
        }
        // An answer that ends too early is not a whole one.
        assert!(ask(&mut sender, url("/broken"), b"").await.is_none());

        // What has begun may finish when the server stops.
        let slow = tokio::spawn(async move { ask(&mut sender, url("/slow"), b"").await });
        tokio::time::sleep(Duration::from_millis(100)).await;
        stop.send(()).unwrap();
        assert_eq!(slow.await.unwrap().unwrap().2, "finished");
        server.await.unwrap().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }
}
