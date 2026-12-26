//! Connections to the gRPC services of others.

use std::{
    collections::BTreeMap,
    future::Future,
    pin::Pin,
    task::{Context, Poll},
    time::Duration,
};

use http::{header::AUTHORIZATION, HeaderValue};
use scafra::{
    foundation::{caller, tracecontext},
    prelude::*,
};
use serde::{Deserialize, Serialize};
use tonic::{
    body::Body,
    transport::{Certificate, Channel, ClientTlsConfig, Endpoint},
};
use tower::Service;
use tracing::Instrument;

/// The section `grpc` of the configuration.
#[derive(Debug, Clone, Default, Serialize, Deserialize, Config)]
#[config(prefix = "grpc")]
#[serde(default)]
pub struct GrpcSettings {
    /// The services that the application calls, by name.
    pub clients: BTreeMap<String, OneGrpcClient>,
}

/// One service that this application calls.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OneGrpcClient {
    /// Where the service is.
    pub url: String,
    /// The limit for one call, until its answer begins. The service is told
    /// too.
    pub timeout_ms: u64,
    /// How long it may take to connect.
    pub connect_timeout_ms: u64,
    /// A token for every call.
    pub bearer: Option<Secret>,
    /// Sends the token of the caller of this application on.
    pub forward_token: bool,
    /// A certificate authority to trust instead of those of the machine, as
    /// PEM.
    pub ca_file: Option<String>,
    /// Allows `http://` in production when a token is sent.
    pub allow_http: bool,
}

impl Default for OneGrpcClient {
    fn default() -> Self {
        Self {
            url: String::new(),
            timeout_ms: 10_000,
            connect_timeout_ms: 2_000,
            bearer: None,
            forward_token: false,
            ca_file: None,
            allow_http: false,
        }
    }
}

/// Why a client cannot be made.
#[derive(Debug, thiserror::Error)]
#[error("`grpc.clients.{client}`: {reason}")]
pub struct GrpcSettingsError {
    client: String,
    reason: String,
}

/// Makes connections from the configuration.
#[derive(Debug, Clone)]
pub struct GrpcClients {
    settings: GrpcSettings,
    is_production: bool,
}

impl GrpcClients {
    /// Makes the clients of the configuration.
    pub fn new(settings: GrpcSettings, is_production: bool) -> Self {
        Self {
            settings,
            is_production,
        }
    }

    /// A connection to the service with this name. It is made at the first
    /// call, so the application starts when the service is away, and again
    /// when it breaks.
    pub fn channel(&self, name: &str) -> Result<GrpcChannel, GrpcSettingsError> {
        let wrong = |reason: String| GrpcSettingsError {
            client: name.to_owned(),
            reason,
        };
        let settings = self.settings.clients.get(name);
        let settings =
            settings.ok_or_else(|| wrong("there are no settings with this name".into()))?;
        let is_open = settings.url.starts_with("http://");
        if !is_open && !settings.url.starts_with("https://") {
            return Err(wrong(
                "`url` must begin with `https://` or `http://`".into(),
            ));
        }
        let has_secret = settings.bearer.is_some() || settings.forward_token;
        if is_open && has_secret && self.is_production && !settings.allow_http {
            return Err(wrong(
                "a token would be sent without encryption; use `https://`, or set `allow_http: true` when the network is trusted".into(),
            ));
        }
        let timeout = Duration::from_millis(settings.timeout_ms);
        let mut endpoint = Endpoint::from_shared(settings.url.clone())
            .map_err(|error| wrong(error.to_string()))?
            .connect_timeout(Duration::from_millis(settings.connect_timeout_ms))
            .http2_keep_alive_interval(Duration::from_secs(30))
            .timeout(timeout);
        if !is_open {
            let tls = match &settings.ca_file {
                Some(file) => {
                    let pem = std::fs::read(file)
                        .map_err(|error| wrong(format!("`{file}` cannot be read: {error}")))?;
                    ClientTlsConfig::new().ca_certificate(Certificate::from_pem(pem))
                }
                None => ClientTlsConfig::new().with_native_roots(),
            };
            endpoint = endpoint
                .tls_config(tls)
                .map_err(|error| wrong(error.to_string()))?;
        }
        let bearer = settings.bearer.as_ref().map(bearer).transpose();
        Ok(GrpcChannel {
            name: name.into(),
            channel: endpoint.connect_lazy(),
            bearer: bearer
                .map_err(|()| wrong("`bearer` has characters that a header cannot have".into()))?,
            forward_token: settings.forward_token,
        })
    }
}

fn bearer(token: &Secret) -> Result<HeaderValue, ()> {
    let mut value = HeaderValue::from_str(&format!("Bearer {}", token.expose())).map_err(|_| ())?;
    value.set_sensitive(true);
    Ok(value)
}

/// A connection for the generated clients. Clones share it.
#[derive(Clone)]
pub struct GrpcChannel {
    name: std::sync::Arc<str>,
    channel: Channel,
    bearer: Option<HeaderValue>,
    forward_token: bool,
}

impl std::fmt::Debug for GrpcChannel {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("GrpcChannel")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

type Answer =
    Pin<Box<dyn Future<Output = Result<http::Response<Body>, tonic::transport::Error>> + Send>>;

impl Service<http::Request<Body>> for GrpcChannel {
    type Response = http::Response<Body>;
    type Error = tonic::transport::Error;
    type Future = Answer;

    fn poll_ready(&mut self, context: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.channel.poll_ready(context)
    }

    fn call(&mut self, mut request: http::Request<Body>) -> Self::Future {
        // `/stock.v1.Stock/Find`
        let path = request.uri().path().trim_start_matches('/').to_owned();
        let (service, method) = path.split_once('/').unwrap_or((&path, ""));
        let span = tracing::trace_span!(
            target: "scafra::trace",
            "grpc",
            otel.name = %path,
            otel.kind = "client",
            otel.status_code = tracing::field::Empty,
            rpc.system = "grpc",
            rpc.service = service,
            rpc.method = method,
            peer.service = %self.name,
            error.type = tracing::field::Empty,
        );
        let forwarded = self
            .forward_token
            .then(caller::token)
            .flatten()
            .and_then(|token| bearer(&token).ok());
        let headers = request.headers_mut();
        if let Some(token) = forwarded.or_else(|| self.bearer.clone()) {
            headers.insert(AUTHORIZATION, token);
        }
        let parent = span.in_scope(tracecontext::traceparent);
        if let Some(Ok(parent)) = parent.map(|parent| parent.parse()) {
            headers.insert("traceparent", parent);
        }
        let answer = self.channel.call(request);
        let seen = span.clone();
        Box::pin(
            async move {
                let answer = answer.await;
                let failed = match &answer {
                    Err(_) => Some("network".to_owned()),
                    // Only there when the call failed before the answer began.
                    Ok(answer) => answer
                        .headers()
                        .get("grpc-status")
                        .and_then(|code| code.to_str().ok())
                        .filter(|&code| code != "0")
                        .map(str::to_owned),
                };
                if let Some(failed) = failed {
                    seen.record("otel.status_code", "error");
                    seen.record("error.type", failed);
                }
                answer
            }
            .instrument(span),
        )
    }
}
