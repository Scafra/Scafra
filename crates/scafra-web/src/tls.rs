//! HTTPS without a proxy. A new certificate is used without a restart.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, PoisonError, RwLock},
    time::Duration,
};

use scafra_foundation::PeerCertificate;
use tokio_rustls::{
    rustls::{
        self,
        crypto::{ring, CryptoProvider},
        pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer},
        server::{danger::ClientCertVerifier, WebPkiClientVerifier},
        RootCertStore, ServerConfig, ServerConnection,
    },
    TlsAcceptor,
};

/// Where the certificate is. Both files are PEM.
#[derive(Debug, Clone)]
pub struct TlsOptions {
    /// The certificate of the server, and after it those that signed it.
    pub certificate: PathBuf,
    /// The private key, as PEM.
    pub key: PathBuf,
    /// Who may connect. `None` asks nobody for a certificate.
    pub clients: Option<ClientOptions>,
    /// Answers with HTTP/3 too. Needs the feature `http3`.
    pub http3: Option<Http3Options>,
    /// How often the files are looked at.
    pub reload: Duration,
}

/// HTTP/3, which uses UDP on the same port.
#[derive(Debug, Clone, Default)]
pub struct Http3Options {
    /// The port that clients see, when it is another one, for example because a
    /// container has a port of its own.
    pub public_port: Option<u16>,
}

/// Clients that show a certificate of their own, which is called mTLS.
#[derive(Debug, Clone)]
pub struct ClientOptions {
    /// The certificates that those of the clients are signed by, as PEM.
    pub signed_by: PathBuf,
    /// Whether a client without a certificate is refused.
    pub required: bool,
}

/// It never says what is in the files.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum TlsError {
    /// The file cannot be read.
    #[error("the {0} could not be read from {1}: {2}")]
    File(&'static str, PathBuf, std::io::Error),
    /// There is no certificate in the file.
    #[error("{0} has no certificate in the PEM format")]
    Certificate(PathBuf),
    /// There is no private key in the file.
    #[error("{0} has no private key in the PEM format")]
    Key(PathBuf),
    /// The certificate and the key do not belong together.
    #[error("the certificate and the key cannot be used together: {0}")]
    Pair(String),
}

/// Accepts connections with the certificate of the moment.
#[derive(Clone)]
pub struct Tls(Arc<Current>);

impl std::fmt::Debug for Tls {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Tls")
            .field("options", &self.0.options)
            .finish_non_exhaustive()
    }
}

struct Current {
    options: TlsOptions,
    loaded: RwLock<Loaded>,
}

struct Loaded {
    files: Files,
    config: Arc<ServerConfig>,
    #[cfg(feature = "http3")]
    quic: Arc<ServerConfig>,
}

impl Loaded {
    fn new(options: &TlsOptions, files: Files) -> Result<Self, TlsError> {
        let mut config = configure(options, &files, rustls::DEFAULT_VERSIONS)?;
        config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
        Ok(Self {
            config: Arc::new(config),
            #[cfg(feature = "http3")]
            quic: {
                // QUIC has TLS 1.3 inside.
                let mut quic = configure(options, &files, &[&rustls::version::TLS13])?;
                quic.alpn_protocols = vec![b"h3".to_vec()];
                Arc::new(quic)
            },
            files,
        })
    }
}

#[derive(PartialEq, Eq)]
struct Files {
    certificate: Vec<u8>,
    key: Vec<u8>,
    clients: Option<Vec<u8>>,
}

fn read(options: &TlsOptions) -> Result<Files, TlsError> {
    let file = |what, path: &PathBuf| {
        std::fs::read(path).map_err(|error| TlsError::File(what, path.clone(), error))
    };
    let clients = options.clients.as_ref();
    Ok(Files {
        certificate: file("certificate", &options.certificate)?,
        key: file("key", &options.key)?,
        clients: clients
            .map(|clients| file("certificate for clients", &clients.signed_by))
            .transpose()?,
    })
}

fn certificates(path: &Path, text: &[u8]) -> Result<Vec<CertificateDer<'static>>, TlsError> {
    CertificateDer::pem_slice_iter(text)
        .collect::<Result<Vec<_>, _>>()
        .ok()
        .filter(|certificates| !certificates.is_empty())
        .ok_or_else(|| TlsError::Certificate(path.to_owned()))
}

/// Who may connect. Nobody is asked for a certificate without `clients`.
fn verifier(options: &TlsOptions, files: &Files) -> Result<Arc<dyn ClientCertVerifier>, TlsError> {
    let (Some(clients), Some(text)) = (&options.clients, &files.clients) else {
        return Ok(WebPkiClientVerifier::no_client_auth());
    };
    let mut roots = RootCertStore::empty();
    for certificate in certificates(&clients.signed_by, text)? {
        roots
            .add(certificate)
            .map_err(|_| TlsError::Certificate(clients.signed_by.clone()))?;
    }
    let provider = Arc::new(cryptography());
    let builder = WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider);
    let builder = if clients.required {
        builder
    } else {
        builder.allow_unauthenticated()
    };
    builder
        .build()
        .map_err(|_| TlsError::Certificate(clients.signed_by.clone()))
}

fn configure(
    options: &TlsOptions,
    files: &Files,
    versions: &[&'static rustls::SupportedProtocolVersion],
) -> Result<ServerConfig, TlsError> {
    let own = certificates(&options.certificate, &files.certificate)?;
    let key = PrivateKeyDer::from_pem_slice(&files.key)
        .map_err(|_| TlsError::Key(options.key.clone()))?;
    let unusable = |error: rustls::Error| TlsError::Pair(error.to_string());
    // TLS 1.2 and 1.3, with the ciphers that rustls recommends.
    ServerConfig::builder_with_provider(Arc::new(cryptography()))
        .with_protocol_versions(versions)
        .map_err(unusable)?
        .with_client_cert_verifier(verifier(options, files)?)
        .with_single_cert(own, key)
        .map_err(unusable)
}

/// The names in the certificate of the client. It has been checked in the
/// handshake, or there would be no connection.
pub(crate) fn certificate_of(connection: &ServerConnection) -> Option<PeerCertificate> {
    names(connection.peer_certificates()?.first()?)
}

/// The names in a certificate that has been checked.
pub(crate) fn names(certificate: &CertificateDer<'_>) -> Option<PeerCertificate> {
    let certificate = webpki::EndEntityCert::try_from(certificate).ok()?;
    let names = certificate
        .valid_uri_names()
        .chain(certificate.valid_dns_names());
    Some(PeerCertificate::verified(names.map(str::to_owned)))
}

/// The same library as the clients of Scafra use. With two of them in one
/// program, rustls stops when a library asks for "the" one.
#[expect(
    deprecated,
    reason = "ring has no post-quantum key exchange; the clients must move at the same time"
)]
pub(crate) fn cryptography() -> CryptoProvider {
    ring::default_provider()
}

impl Tls {
    /// Reads the files, and fails when they cannot be used.
    pub fn open(options: TlsOptions) -> Result<Self, TlsError> {
        let files = read(&options)?;
        let loaded = RwLock::new(Loaded::new(&options, files)?);
        Ok(Self(Arc::new(Current { options, loaded })))
    }

    pub(crate) fn acceptor(&self) -> TlsAcceptor {
        let loaded = self.0.loaded.read();
        let loaded = loaded.unwrap_or_else(PoisonError::into_inner);
        TlsAcceptor::from(Arc::clone(&loaded.config))
    }

    /// Whether HTTP/3 was asked for, and how.
    #[cfg(feature = "http3")]
    pub(crate) fn http3(&self) -> Option<&Http3Options> {
        self.0.options.http3.as_ref()
    }

    #[cfg(feature = "http3")]
    pub(crate) fn for_quic(&self) -> Arc<ServerConfig> {
        let loaded = self.0.loaded.read();
        let loaded = loaded.unwrap_or_else(PoisonError::into_inner);
        Arc::clone(&loaded.quic)
    }

    /// Looks for new files until it is dropped. Connections that are open keep
    /// the certificate that they began with.
    pub(crate) async fn follow_files(self) {
        let mut failed = None;
        loop {
            tokio::time::sleep(self.0.options.reload).await;
            let current = Arc::clone(&self.0);
            let looked = tokio::task::spawn_blocking(move || current.refresh()).await;
            match looked {
                Ok(Ok(true)) => {
                    failed = None;
                    tracing::info!("a new certificate is used");
                }
                Ok(Ok(false)) => failed = None,
                Ok(Err(error)) => {
                    // The files may be written at this moment. Say it once.
                    let text = error.to_string();
                    if failed.as_ref() != Some(&text) {
                        tracing::warn!(%error, "the old certificate is still used");
                        failed = Some(text);
                    }
                }
                Err(_) => return,
            }
        }
    }
}

impl Current {
    fn refresh(&self) -> Result<bool, TlsError> {
        let files = read(&self.options)?;
        let is_same = {
            let loaded = self.loaded.read();
            loaded.unwrap_or_else(PoisonError::into_inner).files == files
        };
        if is_same {
            return Ok(false);
        }
        // Nobody can go on with a login that the old files allowed: the new
        // configuration knows no earlier connections.
        let loaded = Loaded::new(&self.options, files)?;
        *self.loaded.write().unwrap_or_else(PoisonError::into_inner) = loaded;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use axum::{routing::get, Router};
    use scafra_foundation::{ShutdownPolicy, ShutdownReason};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{TcpListener, TcpStream},
    };
    use tokio_rustls::{
        rustls::{pki_types::ServerName, ClientConfig},
        TlsConnector,
    };

    use super::*;
    use crate::connection::{serve, ConnectionOptions};

    fn write(options: &TlsOptions) -> CertificateDer<'static> {
        let made = rcgen::generate_simple_self_signed(["localhost".to_owned()]).unwrap();
        std::fs::write(&options.key, made.signing_key.serialize_pem()).unwrap();
        std::fs::write(&options.certificate, made.cert.pem()).unwrap();
        made.cert.der().clone()
    }

    async fn ask(
        address: std::net::SocketAddr,
        trusted: &CertificateDer<'static>,
        protocol: &str,
    ) -> std::io::Result<(Vec<u8>, String)> {
        let mut roots = RootCertStore::empty();
        roots.add(trusted.clone()).unwrap();
        let mut config = ClientConfig::builder_with_provider(Arc::new(cryptography()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        config.alpn_protocols = vec![protocol.as_bytes().to_vec()];
        let stream = TcpStream::connect(address).await?;
        let name = ServerName::try_from("localhost").unwrap();
        let connector = TlsConnector::from(Arc::new(config));
        let mut stream = connector.connect(name, stream).await?;
        let agreed = stream
            .get_ref()
            .1
            .alpn_protocol()
            .unwrap_or_default()
            .to_vec();
        let mut answer = String::new();
        if protocol == "http/1.1" {
            let request = b"GET / HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n\r\n";
            stream.write_all(request).await?;
            stream.read_to_string(&mut answer).await?;
        }
        Ok((agreed, answer))
    }

    #[tokio::test]
    async fn a_new_certificate_is_used_without_a_restart() {
        let directory = std::env::temp_dir().join(format!("scafra-tls-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let options = TlsOptions {
            certificate: directory.join("server.crt"),
            key: directory.join("server.key"),
            clients: None,
            http3: None,
            reload: Duration::from_millis(20),
        };
        let first = write(&options);
        let tls = Tls::open(options.clone()).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let connection = ConnectionOptions {
            tls: Some(tls),
            ..ConnectionOptions::default()
        };
        let server = tokio::spawn(serve(
            listener,
            Router::new().route("/", get(|| async { "safe" })),
            async move {
                let _ = stopped.await;
                Ok(ShutdownReason::ApplicationRequest)
            },
            ShutdownPolicy::new(Duration::from_secs(5), true),
            connection,
            Default::default(),
        ));
        let (protocol, answer) = ask(address, &first, "http/1.1").await.unwrap();
        assert_eq!(protocol, b"http/1.1");
        assert!(answer.ends_with("safe"), "{answer}");
        assert_eq!(ask(address, &first, "h2").await.unwrap().0, b"h2");

        // Half of a pair changes nothing.
        std::fs::write(&options.certificate, "not a certificate").unwrap();
        tokio::time::sleep(Duration::from_millis(80)).await;
        ask(address, &first, "http/1.1").await.unwrap();

        let second = write(&options);
        tokio::time::sleep(Duration::from_millis(120)).await;
        ask(address, &second, "http/1.1").await.unwrap();
        ask(address, &first, "http/1.1").await.unwrap_err();
        // A client without TLS gets no answer, and disturbs nobody.
        let mut open = TcpStream::connect(address).await.unwrap();
        open.write_all(b"GET / HTTP/1.1\r\n\r\n").await.unwrap();
        let mut answer = Vec::new();
        let _ = open.read_to_end(&mut answer).await;
        assert!(!answer.starts_with(b"HTTP"));
        ask(address, &second, "http/1.1").await.unwrap();

        stop.send(()).unwrap();
        server.await.unwrap().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    async fn a_tls_connection_over_the_limit_is_closed_at_once() {
        let directory =
            std::env::temp_dir().join(format!("scafra-tls-overflow-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let options = TlsOptions {
            certificate: directory.join("server.crt"),
            key: directory.join("server.key"),
            clients: None,
            http3: None,
            reload: Duration::from_secs(60),
        };
        let trusted = write(&options);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let connection = ConnectionOptions {
            tls: Some(Tls::open(options).unwrap()),
            max_connections: 1,
            ..ConnectionOptions::default()
        };
        let server = tokio::spawn(serve(
            listener,
            Router::new().route("/", get(|| async { "safe" })),
            async move {
                let _ = stopped.await;
                Ok(ShutdownReason::ApplicationRequest)
            },
            ShutdownPolicy::new(Duration::from_secs(5), true),
            connection,
            Default::default(),
        ));
        let occupied = TcpStream::connect(address).await.unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
        // No handshake is made for it: the client fails instead of waiting.
        let refused = tokio::time::timeout(Duration::from_secs(1), ask(address, &trusted, "h2"))
            .await
            .expect("a TLS connection over the limit must not be left waiting");
        assert!(refused.is_err());
        drop(occupied);
        tokio::time::sleep(Duration::from_millis(20)).await;
        let (_, answer) = ask(address, &trusted, "http/1.1").await.unwrap();
        assert!(answer.ends_with("safe"), "{answer}");
        stop.send(()).unwrap();
        server.await.unwrap().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }

    /// An authority, and what it signs: PEM of a certificate with its key.
    struct Authority(rcgen::CertifiedIssuer<'static, rcgen::KeyPair>);

    impl Authority {
        fn new() -> Self {
            let mut wanted = rcgen::CertificateParams::default();
            wanted.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
            let key = rcgen::KeyPair::generate().unwrap();
            Self(rcgen::CertifiedIssuer::self_signed(wanted, key).unwrap())
        }

        fn client(&self, address: &str) -> (CertificateDer<'static>, PrivateKeyDer<'static>) {
            let mut wanted = rcgen::CertificateParams::new(["orders.internal".to_owned()]).unwrap();
            let address = rcgen::SanType::URI(address.try_into().unwrap());
            wanted.subject_alt_names.push(address);
            wanted.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ClientAuth];
            let key = rcgen::KeyPair::generate().unwrap();
            let made = wanted.signed_by(&key, &self.0).unwrap();
            let key = PrivateKeyDer::from_pem_slice(key.serialize_pem().as_bytes()).unwrap();
            (made.der().clone(), key)
        }
    }

    type Shown = Option<(CertificateDer<'static>, PrivateKeyDer<'static>)>;

    /// What the server knows about a client that shows this certificate.
    async fn meet(
        tls: &Tls,
        trusted: &CertificateDer<'static>,
        shown: Shown,
    ) -> Option<Vec<String>> {
        let mut roots = RootCertStore::empty();
        roots.add(trusted.clone()).unwrap();
        let config = ClientConfig::builder_with_provider(Arc::new(cryptography()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots);
        let config = match shown {
            Some((certificate, key)) => config
                .with_client_auth_cert(vec![certificate], key)
                .unwrap(),
            None => config.with_no_client_auth(),
        };
        let (near, far) = tokio::io::duplex(16 * 1024);
        let name = ServerName::try_from("localhost").unwrap();
        let connector = TlsConnector::from(Arc::new(config));
        let client = tokio::spawn(async move {
            let mut stream = connector.connect(name, near).await?;
            stream.read_u8().await
        });
        let accepted = tls.acceptor().accept(far).await;
        let names = accepted.ok().map(|stream| {
            let certificate = certificate_of(stream.get_ref().1);
            certificate.map_or_else(Vec::new, |shown| shown.names().to_vec())
        });
        let _ = client.await.unwrap();
        names
    }

    #[tokio::test]
    async fn a_client_shows_a_certificate_from_the_right_authority() {
        let directory = std::env::temp_dir().join(format!("scafra-mtls-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let (ours, theirs) = (Authority::new(), Authority::new());
        let signed_by = directory.join("clients.crt");
        std::fs::write(&signed_by, ours.0.pem()).unwrap();
        let mut options = TlsOptions {
            certificate: directory.join("server.crt"),
            key: directory.join("server.key"),
            clients: Some(ClientOptions {
                signed_by: signed_by.clone(),
                required: true,
            }),
            http3: None,
            reload: Duration::from_secs(60),
        };
        let server = write(&options);
        let orders = "spiffe://shop/orders";
        let strict = Tls::open(options.clone()).unwrap();
        let names = meet(&strict, &server, Some(ours.client(orders))).await;
        assert_eq!(names.unwrap(), [orders, "orders.internal"]);
        assert_eq!(meet(&strict, &server, None).await, None);
        assert_eq!(
            meet(&strict, &server, Some(theirs.client(orders))).await,
            None
        );

        // Without a certificate a client may connect, but not with a wrong one.
        options.clients.as_mut().unwrap().required = false;
        let open = Tls::open(options).unwrap();
        assert_eq!(meet(&open, &server, None).await, Some(Vec::new()));
        assert_eq!(
            meet(&open, &server, Some(theirs.client(orders))).await,
            None
        );

        // Another authority is trusted from the moment that the file changes.
        std::fs::write(&signed_by, theirs.0.pem()).unwrap();
        assert!(strict.0.refresh().unwrap());
        assert_eq!(
            meet(&strict, &server, Some(ours.client(orders))).await,
            None
        );
        assert!(meet(&strict, &server, Some(theirs.client(orders)))
            .await
            .is_some());

        // An empty list would let nobody in, or everybody: it is refused.
        std::fs::write(&signed_by, "").unwrap();
        assert!(strict.0.refresh().is_err());
        std::fs::remove_dir_all(directory).unwrap();
    }
}
