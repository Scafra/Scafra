use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use reqwest::{
    header::{HeaderMap, HeaderName, HeaderValue, AUTHORIZATION, RETRY_AFTER},
    Method, StatusCode,
};
use scafra::{
    extension::Extension,
    foundation::{
        caller,
        metrics::{Histogram, Metrics},
        tracecontext,
    },
    prelude::*,
    reports::Report,
    resilience::{CircuitBreaker, Guard, Policy, Retry},
};
use serde_json::json;
use tracing::Instrument;
use url::Url;

use crate::{
    addresses::{was_refused, Rules},
    call::Parts,
    call::Target,
    connections::Connections,
    fake::{FakeHttp, Kind, SentRequest},
    token::Tokens,
    Answer, AnswerParts, Call, ClientError, ClientSettings, ClientsSettings, Refusal,
};

/// A stream has a limit for each part, and this one for all of them.
const LONGEST_STREAM: Duration = Duration::from_secs(24 * 60 * 60);

/// Makes the clients of an application from its configuration.
#[derive(Debug, Clone)]
pub struct Clients(Arc<Known>);

#[derive(Debug)]
struct Known {
    settings: ClientsSettings,
    around: Around,
    made: std::sync::Mutex<Vec<Client>>,
}

/// The parts of the application that a client uses.
#[derive(Debug, Clone, Default)]
pub(crate) struct Around {
    pub(crate) metrics: Option<Arc<Metrics>>,
    pub(crate) fake: Option<FakeHttp>,
    pub(crate) is_production: bool,
}

impl Around {
    pub(crate) fn of(extension: &Extension) -> Self {
        Self {
            metrics: Some(Arc::clone(extension.metrics())),
            fake: extension.is_test().then(|| extension.shared::<FakeHttp>()),
            is_production: extension.is_production(),
        }
    }
}

impl Clients {
    /// Clients outside an application.
    pub fn new(settings: ClientsSettings) -> Self {
        Self::with(settings, Around::default())
    }

    fn with(settings: ClientsSettings, around: Around) -> Self {
        Self(Arc::new(Known {
            settings,
            around,
            made: std::sync::Mutex::default(),
        }))
    }

    pub(crate) fn for_application(
        settings: &ClientsSettings,
        extension: &Extension,
    ) -> Result<Self, ClientError> {
        let clients = Self::with(settings.clone(), Around::of(extension));
        let known = Arc::clone(&clients.0);
        extension.report(Report::new("clients", "HTTP clients", move || {
            let all = known.describe();
            async move { all }
        }));
        Ok(clients)
    }

    /// For a library that makes its own clients with [`Clients::client_with`],
    /// in an application that may not use this library itself.
    pub fn for_library(extension: &Extension) -> Self {
        Self::with(ClientsSettings::default(), Around::of(extension))
    }

    /// The client with this name. `url` is used when the configuration has
    /// none.
    pub fn client(&self, name: &'static str, url: Option<&str>) -> Result<Client, ClientError> {
        let settings = self.0.settings.all.get(name).cloned().unwrap_or_default();
        self.make(name, &settings, url)
    }

    /// A client of a library that has its own configuration, such as
    /// `scafra-ai`.
    pub fn client_with(
        &self,
        name: &'static str,
        settings: ClientSettings,
    ) -> Result<Client, ClientError> {
        self.make(name, &settings, None)
    }

    fn make(
        &self,
        name: &'static str,
        settings: &ClientSettings,
        url: Option<&str>,
    ) -> Result<Client, ClientError> {
        let client = Client::new(name, settings, url, &self.0.around)?;
        self.0
            .made
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(client.clone());
        Ok(client)
    }
}

impl Known {
    fn describe(&self) -> serde_json::Value {
        let made = self
            .made
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        made.iter()
            .map(|client| {
                let state = &client.0;
                json!({
                    "name": state.name,
                    "url": state.base.as_ref().map(Url::as_str),
                    "timeoutMs": state.timeout.as_millis() as u64,
                    "attempts": state.guard.policy().retry.attempts,
                    "circuit": state.guard.circuit_state(),
                    "forwardsToken": state.forward_token,
                    "publicOnly": state.rules.public_only,
                })
            })
            .collect()
    }
}

/// The connection to one service. Clones share it.
#[derive(Clone)]
pub struct Client(Arc<State>);

struct State {
    name: &'static str,
    /// `None` for `PublicWeb`, whose calls have whole addresses.
    base: Option<Url>,
    http: Arc<Connections>,
    rules: Rules,
    guard: Arc<Guard>,
    timeout: Duration,
    headers: HeaderMap,
    tokens: Option<Tokens>,
    forward_token: bool,
    largest: usize,
    duration: Option<Histogram>,
    fake: Option<FakeHttp>,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Client")
            .field("name", &self.0.name)
            .finish_non_exhaustive()
    }
}

impl Client {
    pub(crate) fn new(
        name: &'static str,
        settings: &ClientSettings,
        url: Option<&str>,
        around: &Around,
    ) -> Result<Self, ClientError> {
        let wrong = |reason: &str| ClientError::Settings {
            client: name,
            reason: reason.to_owned(),
        };
        let in_test = format!("http://{}.invalid", name.replace('_', "-"));
        let url = settings
            .url
            .as_deref()
            .or(url)
            .or(around.fake.is_some().then_some(in_test.as_str()))
            .ok_or_else(|| wrong("set `url` to the address of the service"))?;
        let url = Url::parse(url)
            .ok()
            .filter(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
            .ok_or_else(|| wrong("`url` must look like `https://payments.example.com`"))?;
        if !url.username().is_empty() || url.password().is_some() {
            return Err(wrong(
                "write the login as `username` and `password`, not in `url`",
            ));
        }
        if around.is_production
            && url.scheme() == "http"
            && settings.has_secrets()
            && !settings.allow_http
        {
            return Err(wrong(
                "a secret would be sent without encryption; use `https://`, or set `allow_http: true` when the network is trusted",
            ));
        }
        let own = url.host_str().unwrap_or_default().to_owned();
        let rules = Rules {
            public_only: settings.public_only,
            hosts: Some(
                settings
                    .allowed_hosts
                    .iter()
                    .cloned()
                    .chain([own])
                    .collect(),
            ),
        };
        rules
            .check(&url)
            .map_err(|_| wrong("`url` is inside the network, and `public_only` is on"))?;
        Self::build(name, settings, Some(url), rules, around)
    }

    pub(crate) fn build(
        name: &'static str,
        settings: &ClientSettings,
        base: Option<Url>,
        rules: Rules,
        around: &Around,
    ) -> Result<Self, ClientError> {
        let wrong = |reason: String| ClientError::Settings {
            client: name,
            reason,
        };
        if settings.timeout_ms == 0 || settings.connect_timeout_ms == 0 {
            return Err(wrong(
                "`timeout_ms` and `connect_timeout_ms` are at least 1, because a call without a limit can wait for ever"
                    .to_owned(),
            ));
        }
        let http = Arc::new(Connections::new(settings, &rules).map_err(wrong)?);
        let circuit = (settings.circuit_failures > 0).then(|| CircuitBreaker {
            failures: settings.circuit_failures,
            open: Duration::from_millis(settings.circuit_open_ms),
        });
        let first = Duration::from_millis(settings.retry_delay_ms);
        let policy = Policy {
            retry: Retry::new(settings.retries.saturating_add(1))
                .with_delay(first, Duration::from_secs(10)),
            circuit,
            concurrency: (settings.concurrency > 0).then_some(settings.concurrency),
        };
        let (guard, duration) = match &around.metrics {
            Some(metrics) => {
                let duration = metrics.histogram(
                    "http.client.request.duration",
                    "Time until another service has answered.",
                );
                (metrics.guard(name, policy), Some(duration))
            }
            None => (Arc::new(Guard::new(name, policy)), None),
        };
        Ok(Self(Arc::new(State {
            name,
            base,
            http,
            rules,
            guard,
            timeout: Duration::from_millis(settings.timeout_ms),
            headers: headers(settings).map_err(wrong)?,
            tokens: settings.oauth.clone().map(Tokens::new),
            forward_token: settings.forward_token,
            largest: settings.max_answer_bytes,
            duration,
            fake: around.fake.clone(),
        })))
    }

    /// The name in the configuration and the metrics.
    pub fn name(&self) -> &'static str {
        self.0.name
    }

    /// A call of a path such as `/orders/{id}`.
    pub fn call(&self, method: Method, route: &'static str) -> Call {
        Call::new(self.clone(), method, Target::Route(route))
    }

    /// Counts that something else was used in place of an answer.
    #[doc(hidden)]
    pub fn fell_back(&self) {
        self.0.guard.fell_back();
    }

    pub(crate) async fn send(&self, call: Call) -> Result<Answer, ClientError> {
        let parts = self.guarded(&call, false).await?;
        match parts {
            Received::Whole(answer) => Ok(answer),
            Received::Parts(_) => Err(self.mixed_up()),
        }
    }

    pub(crate) async fn stream(&self, call: Call) -> Result<AnswerParts, ClientError> {
        match self.guarded(&call, true).await? {
            Received::Parts(parts) => Ok(parts),
            Received::Whole(_) => Err(self.mixed_up()),
        }
    }

    /// Cannot happen: `exchange` gives what it was asked for.
    fn mixed_up(&self) -> ClientError {
        ClientError::Answer {
            client: self.0.name,
            reason: "it came in another way".to_owned(),
        }
    }

    async fn guarded(&self, call: &Call, in_parts: bool) -> Result<Received, ClientError> {
        let nowhere = || ClientError::Settings {
            client: self.0.name,
            reason: "the client has no address".to_owned(),
        };
        let url = match (&self.0.base, &call.target) {
            (Some(base), _) | (None, Target::Url(base)) => call.url(base)?,
            (None, Target::Route(_)) => return Err(nowhere()),
        };
        self.0
            .rules
            .check(&url)
            .map_err(|_| ClientError::Address(self.0.name))?;
        let is_repeatable = matches!(
            call.method,
            Method::GET | Method::HEAD | Method::OPTIONS | Method::PUT | Method::DELETE
        );
        let retry = match call.retry {
            Some(retry) => retry,
            None if is_repeatable => self.0.guard.policy().retry,
            None => Retry::NEVER,
        };
        self.0
            .guard
            .protect(
                retry,
                || self.attempt(&url, call, in_parts),
                ClientError::is_temporary,
            )
            .await
            .map_err(|failed| failed.error)
    }

    async fn attempt(
        &self,
        url: &Url,
        call: &Call,
        in_parts: bool,
    ) -> Result<Received, ClientError> {
        let started = Instant::now();
        let method = call.method.as_str();
        let host = url.host_str().unwrap_or_default();
        // As in the server: the path can be personal data, and is not here.
        let span = tracing::trace_span!(
            target: "scafra::trace",
            "http",
            otel.name = %format_args!("{method} {}", call.template()),
            otel.kind = "client",
            otel.status_code = tracing::field::Empty,
            http.request.method = method,
            http.response.status_code = tracing::field::Empty,
            server.address = host,
            server.port = url.port_or_known_default(),
            url.template = call.template(),
            error.type = tracing::field::Empty,
        );
        let result = self
            .exchange(url, call, in_parts)
            .instrument(span.clone())
            .await;
        let status = match &result {
            Ok(received) => Some(received.status().as_u16()),
            Err(error) => error.status(),
        };
        if let Some(status) = status {
            span.record("http.response.status_code", status);
        }
        let failure = match &result {
            Err(ClientError::Timeout(_)) => "timeout",
            Err(ClientError::Refused(_)) => "status",
            Err(_) => "network",
            Ok(_) => "",
        };
        if !failure.is_empty() {
            span.record("otel.status_code", "error");
            span.record("error.type", failure);
        }
        if let Some(duration) = &self.0.duration {
            let status = status.map_or_else(String::new, |status| status.to_string());
            duration.record(
                started.elapsed(),
                &[
                    ("client", self.0.name),
                    ("http.request.method", method),
                    ("url.template", call.template()),
                    ("http.response.status_code", &status),
                    ("error.type", failure),
                ],
            );
        }
        result
    }

    /// The headers of one attempt, in the order in which they win.
    async fn all_headers(&self, call: &Call) -> Result<HeaderMap, ClientError> {
        let mut headers = self.0.headers.clone();
        let bearer = |token: &str| {
            let value = HeaderValue::from_str(&format!("Bearer {token}"));
            value
                .map(|mut value| {
                    value.set_sensitive(true);
                    value
                })
                .map_err(|_| ClientError::Argument {
                    client: self.0.name,
                    reason: "the token has characters that a header cannot have".to_owned(),
                })
        };
        if let (Some(tokens), None) = (&self.0.tokens, &self.0.fake) {
            let token = tokens.token(self.0.name, &self.0.http.now().await).await?;
            headers.insert(AUTHORIZATION, bearer(token.expose())?);
        }
        if self.0.forward_token {
            if let Some(token) = caller::token() {
                headers.insert(AUTHORIZATION, bearer(token.expose())?);
            }
        }
        if let Some(Ok(parent)) = tracecontext::traceparent().map(|parent| parent.parse()) {
            headers.insert(HeaderName::from_static("traceparent"), parent);
        }
        for (name, value) in &call.headers {
            headers.insert(name, value.clone());
        }
        Ok(headers)
    }

    async fn exchange(
        &self,
        url: &Url,
        call: &Call,
        in_parts: bool,
    ) -> Result<Received, ClientError> {
        let limit = call.timeout.unwrap_or(self.0.timeout);
        let work = async {
            let headers = self.all_headers(call).await?;
            match self.fake_answer(url, call, &headers)? {
                Some(answer) if in_parts && answer.status.is_success() => {
                    Ok(Received::Parts(AnswerParts {
                        client: self.0.name,
                        status: answer.status,
                        headers: answer.headers,
                        parts: Parts::Whole(Some(answer.body)),
                        limit,
                        left: self.0.largest,
                    }))
                }
                Some(answer) => Ok(Received::Whole(answer)),
                None => {
                    let answer = self.begin(url, call, headers, in_parts, limit).await?;
                    if in_parts && answer.status().is_success() {
                        let (status, headers) = (answer.status(), answer.headers().clone());
                        return Ok(Received::Parts(AnswerParts {
                            client: self.0.name,
                            status,
                            headers,
                            parts: Parts::Network(Box::new(answer)),
                            limit,
                            left: self.0.largest,
                        }));
                    }
                    self.whole(answer).await.map(Received::Whole)
                }
            }
        };
        let received = tokio::time::timeout(limit, work)
            .await
            .map_err(|_| ClientError::Timeout(self.0.name))??;
        let answer = match received {
            Received::Whole(answer) if !answer.status.is_success() => answer,
            received => return Ok(received),
        };
        if answer.status == StatusCode::UNAUTHORIZED {
            if let Some(tokens) = &self.0.tokens {
                tokens.forget().await;
            }
        }
        let wait = answer.headers.get(RETRY_AFTER);
        let wait = wait.and_then(|wait| wait.to_str().ok()?.trim().parse().ok());
        let refusal = Refusal::new(
            self.0.name,
            answer.status.as_u16(),
            wait.map(Duration::from_secs),
            answer.body,
        );
        Err(ClientError::Refused(Box::new(refusal)))
    }

    async fn begin(
        &self,
        url: &Url,
        call: &Call,
        headers: HeaderMap,
        in_parts: bool,
        limit: Duration,
    ) -> Result<reqwest::Response, ClientError> {
        let mut request = self
            .0
            .http
            .now()
            .await
            .request(call.method.clone(), url.clone())
            // The limit of the connections is for calls without their own.
            .timeout(if in_parts { LONGEST_STREAM } else { limit })
            .headers(headers);
        if let Some(body) = &call.body {
            request = request.body(body.clone());
        }
        let answer = request.send().await;
        answer.map_err(|error| failed(self.0.name, error))
    }

    async fn whole(&self, mut answer: reqwest::Response) -> Result<Answer, ClientError> {
        let (status, headers) = (answer.status(), std::mem::take(answer.headers_mut()));
        let mut body = Vec::new();
        let failed = |error| failed(self.0.name, error);
        while let Some(chunk) = answer.chunk().await.map_err(failed)? {
            if body.len() + chunk.len() > self.0.largest {
                return Err(ClientError::Answer {
                    client: self.0.name,
                    reason: format!("it has more than {} bytes", self.0.largest),
                });
            }
            body.extend_from_slice(&chunk);
        }
        Ok(Answer {
            client: self.0.name,
            status,
            headers,
            body: body.into(),
        })
    }

    fn fake_answer(
        &self,
        url: &Url,
        call: &Call,
        headers: &HeaderMap,
    ) -> Result<Option<Answer>, ClientError> {
        let Some(fake) = &self.0.fake else {
            return Ok(None);
        };
        let mut address = url.clone();
        address.set_query(None);
        let path = if self.0.base.is_some() {
            url.path().to_owned()
        } else {
            address.to_string()
        };
        let sent = SentRequest {
            method: call.method.to_string(),
            path,
            query: url.query().map(str::to_owned),
            headers: headers.clone(),
            body: call.body.clone().unwrap_or_default(),
        };
        let reply = fake
            .reply(self.0.name, sent)
            .map_err(ClientError::NoAnswer)?;
        match reply.map(|reply| reply.0) {
            None => Ok(None),
            Some(Kind::Answer(status, headers, body)) => Ok(Some(Answer {
                client: self.0.name,
                status,
                headers,
                body,
            })),
            Some(Kind::Timeout) => Err(ClientError::Timeout(self.0.name)),
            Some(Kind::Unreachable) => Err(ClientError::Network {
                client: self.0.name,
                source: "the test says that nobody answers".into(),
            }),
        }
    }
}

/// What an attempt gives: everything, or something to read it from.
enum Received {
    Whole(Answer),
    Parts(AnswerParts),
}

impl Received {
    fn status(&self) -> StatusCode {
        match self {
            Self::Whole(answer) => answer.status,
            Self::Parts(parts) => parts.status,
        }
    }
}

pub(crate) fn failed(client: &'static str, error: reqwest::Error) -> ClientError {
    if error.is_timeout() {
        ClientError::Timeout(client)
    } else if was_refused(&error) {
        ClientError::Address(client)
    } else {
        ClientError::Network {
            client,
            source: error.without_url().into(),
        }
    }
}

fn headers(settings: &ClientSettings) -> Result<HeaderMap, String> {
    let mut headers = HeaderMap::new();
    for (name, value) in &settings.headers {
        let key = HeaderName::try_from(name.as_str())
            .map_err(|_| format!("`headers.{name}` is not the name of a header"))?;
        let mut value = HeaderValue::from_str(value.expose())
            .map_err(|_| format!("`headers.{name}` has characters that a header cannot have"))?;
        value.set_sensitive(true);
        headers.insert(key, value);
    }
    let ways = [
        settings.bearer.is_some(),
        settings.username.is_some() || settings.password.is_some(),
        settings.oauth.is_some(),
    ];
    if ways.into_iter().filter(|way| *way).count() > 1 {
        return Err("choose one of `bearer`, `username` with `password`, and `oauth`".to_owned());
    }
    let login = match (&settings.bearer, &settings.username, &settings.password) {
        (Some(token), ..) => Some(format!("Bearer {}", token.expose())),
        (None, Some(name), Some(password)) => Some(basic(name, password.expose())),
        (None, None, None) => None,
        _ => return Err("`username` and `password` belong together".to_owned()),
    };
    if let Some(login) = login {
        let mut value = HeaderValue::from_str(&login)
            .map_err(|_| "the login has characters that a header cannot have".to_owned())?;
        value.set_sensitive(true);
        headers.insert(AUTHORIZATION, value);
    }
    Ok(headers)
}

fn basic(name: &str, password: &str) -> String {
    use base64::Engine as _;
    let login = base64::engine::general_purpose::STANDARD.encode(format!("{name}:{password}"));
    format!("Basic {login}")
}
