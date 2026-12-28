//! Tests of the whole application, in memory or over a real port.
//!
//! ```ignore
//! #[scafra::test(replace(fake_orders))]
//! async fn only_clerks_see_orders(app: TestApp) {
//!     app.get("/orders").await.assert_status(401);
//!     let clerk = app.as_user("ada").with_roles(["clerk"]);
//!     clerk.get("/orders").await.assert_status(200);
//! }
//! ```
//!
//! `#[scafra::test(server)]` sends the requests of the same test over a real
//! port, and so does every test with `SCAFRA_TEST_SERVER=true`.

use std::{
    future::Future,
    net::SocketAddr,
    pin::Pin,
    sync::{Arc, Mutex, PoisonError},
};

use axum::{
    body::{to_bytes, Body, Bytes},
    http::{header, HeaderMap, Method, Request, StatusCode},
    response::Response,
};
use serde::{de::DeserializeOwned, Serialize};
use tower::ServiceExt;

use scafra_core::GraphExplanation;

use crate::{
    __private::{Booted, GraphContext},
    core::AsyncResourceSet,
    web::{
        serve_finalized_listener_with_shutdown, shutdown_channel, FinalizedRouter, ShutdownHandle,
    },
    ConfigError, ConfigLoader, ShutdownPolicy, ShutdownReason, StartupError,
};

const BODY_LIMIT: usize = 64 * 1024 * 1024;

type Stop = Pin<Box<dyn Future<Output = ()> + Send>>;

/// A running application. Requests go through every middleware and policy.
#[derive(Clone)]
pub struct TestApp {
    context: GraphContext,
    router: axum::Router,
    user: Option<crate::web::TestUser>,
    cookies: Option<Cookies>,
    address: Option<SocketAddr>,
    explanation: Option<&'static GraphExplanation>,
    stop: Arc<Mutex<Option<Stop>>>,
    /// The description of the API that answers are compared with.
    contract: Contract,
}

#[cfg(feature = "openapi")]
type Contract = Option<Arc<serde_json::Value>>;
#[cfg(not(feature = "openapi"))]
type Contract = ();

impl TestApp {
    /// Begins a `GET` request.
    pub fn get(&self, path: &str) -> TestRequest {
        self.request(Method::GET, path)
    }
    /// Begins a `POST` request.
    pub fn post(&self, path: &str) -> TestRequest {
        self.request(Method::POST, path)
    }
    /// Begins a `PUT` request.
    pub fn put(&self, path: &str) -> TestRequest {
        self.request(Method::PUT, path)
    }
    /// Begins a `PATCH` request.
    pub fn patch(&self, path: &str) -> TestRequest {
        self.request(Method::PATCH, path)
    }
    /// Begins a `DELETE` request.
    pub fn delete(&self, path: &str) -> TestRequest {
        self.request(Method::DELETE, path)
    }

    /// The clock of the application. It shows the time when the test began, and
    /// stands still until the test moves it.
    pub fn clock(&self) -> &crate::clock::TestClock {
        self.context
            .test_clock()
            .unwrap_or_else(|| panic!("the application was not started by `#[scafra::test]`"))
    }

    /// Moves the clock and waits for the jobs that are due.
    ///
    /// ```ignore
    /// app.advance(Duration::from_secs(24 * 3600)).await;
    /// assert_eq!(orders.abandoned().await?, 0);
    /// ```
    pub async fn advance(&self, duration: std::time::Duration) {
        #[cfg(feature = "jobs")]
        if let Some(jobs) = self.context.jobs() {
            jobs.settled().await;
        }
        self.clock().advance(duration);
        #[cfg(feature = "jobs")]
        if let Some(jobs) = self.context.jobs() {
            jobs.settled().await;
        }
    }

    /// Waits for the work that goes on after an answer, such as functions with
    /// `#[on_event(background)]` and tasks of `Tasks::spawn`.
    ///
    /// ```ignore
    /// app.post("/orders").json(&order).await.assert_status(201);
    /// app.settle().await;
    /// assert!(app.shared::<Outbox>().last_to("ada@example.com").is_some());
    /// ```
    ///
    /// # Panics
    ///
    /// When the work is not done after half a minute.
    pub async fn settle(&self) {
        const LONGEST: std::time::Duration = std::time::Duration::from_secs(30);
        let runtime = self.context.runtime();
        let tasks = runtime.get::<crate::Tasks>();
        let others = runtime
            .get::<crate::extension::Settlers>()
            .unwrap_or_default();
        let settled = async {
            loop {
                if let Some(tasks) = &tasks {
                    tasks.settled().await;
                }
                let mut waited = false;
                for wait in &others.0 {
                    waited |= wait().await;
                }
                // What was waited for can have started something else.
                if !waited {
                    return;
                }
            }
        };
        if tokio::time::timeout(LONGEST, settled).await.is_err() {
            let mut running = tasks
                .map(|tasks| tasks.report())
                .unwrap_or_default()
                .into_iter()
                .filter(|task| task.state == crate::tasks::TaskState::Running)
                .map(|task| task.name)
                .collect::<Vec<_>>();
            if running.is_empty() {
                running.push("messages or queued jobs".to_owned());
            }
            panic!("still running after {LONGEST:?}: {}", running.join(", "));
        }
    }

    /// Runs a job at once and fails the test when the job fails.
    #[cfg(feature = "jobs")]
    pub async fn run_job(&self, name: &str) {
        let Some(jobs) = self.context.jobs() else {
            panic!("the application has no jobs");
        };
        if let Err(error) = jobs.run(name).await {
            panic!("{error}");
        }
    }

    /// Begins a request with any method.
    pub fn request(&self, method: Method, path: &str) -> TestRequest {
        let mut request = Request::new(Body::empty());
        *request.method_mut() = method;
        *request.uri_mut() = path
            .parse()
            .unwrap_or_else(|error| panic!("`{path}` is not a valid path: {error}"));
        if let Some(user) = &self.user {
            match self.address {
                Some(_) => {
                    let user = header::HeaderValue::from_bytes(&encode(user))
                        .unwrap_or_else(|_| panic!("the name of the user is not valid"));
                    request.headers_mut().insert(TEST_USER, user);
                }
                None => {
                    request.extensions_mut().insert(user.clone());
                }
            }
        }
        if let Some(cookies) = &self.cookies {
            let headers = request.headers_mut();
            let site = header::HeaderValue::from_static("same-origin");
            headers.insert("sec-fetch-site", site);
            let html = header::HeaderValue::from_static("text/html,*/*;q=0.8");
            headers.insert(header::ACCEPT, html);
            if let Some(cookie) = cookies.header() {
                headers.insert(header::COOKIE, cookie);
            }
        }
        TestRequest {
            // It is `()` without the feature `openapi`.
            #[allow(clippy::clone_on_copy, clippy::unit_arg)]
            contract: self.contract.clone(),
            router: self.router.clone(),
            cookies: self.cookies.clone(),
            address: self.address,
            request,
        }
    }

    /// Compares every answer with the OpenAPI document of the application. A
    /// test then fails when a status, a field or a type is not in it.
    /// `SCAFRA_TEST_CONTRACT=true` does the same for every test.
    ///
    /// ```ignore
    /// #[scafra::test]
    /// async fn orders_are_as_documented(app: TestApp) {
    ///     let app = app.with_contract();
    ///     app.get("/orders/1").await.assert_status(200);
    /// }
    /// ```
    #[cfg(feature = "openapi")]
    pub fn with_contract(&self) -> Self {
        let mut app = self.clone();
        app.contract = self
            .context
            .program()
            .map(|program| Arc::new(program.contract(&self.context)));
        app
    }

    /// A browser with cookies of its own, whose requests come from pages of the
    /// application. Redirects are not followed.
    ///
    /// ```ignore
    /// let ada = app.browser();
    /// ada.post("/login").form(&[("email", "ada@example.com"), ("password", "…")]).await;
    /// ada.get("/account").await.assert_status(200);
    /// ```
    pub fn browser(&self) -> Self {
        Self {
            cookies: Some(Cookies::default()),
            ..self.clone()
        }
    }

    /// The value of a cookie that the application gave to this browser.
    pub fn cookie(&self, name: &str) -> Option<String> {
        let cookies = self.cookies.as_ref()?;
        let cookies = cookies.0.lock().unwrap_or_else(PoisonError::into_inner);
        cookies.get(name).cloned()
    }

    /// Sends the following requests as this user, without an identity provider.
    pub fn as_user(&self, name: &str) -> Self {
        Self {
            user: Some(crate::web::TestUser {
                name: name.to_owned(),
                ..Default::default()
            }),
            ..self.clone()
        }
    }

    /// The user has these roles.
    pub fn with_roles<I: Into<String>>(mut self, roles: impl IntoIterator<Item = I>) -> Self {
        self.user.get_or_insert_with(Default::default).roles =
            roles.into_iter().map(Into::into).collect();
        self
    }

    /// The user has these scopes.
    pub fn with_scopes<I: Into<String>>(mut self, scopes: impl IntoIterator<Item = I>) -> Self {
        self.user.get_or_insert_with(Default::default).scopes =
            scopes.into_iter().map(Into::into).collect();
        self
    }

    /// The customer that the user belongs to, with `data.tenants.from: user`.
    pub fn with_tenant(mut self, tenant: &str) -> Self {
        self.user.get_or_insert_with(Default::default).tenant = Some(tenant.to_owned());
        self
    }

    /// Where the application listens, with `#[scafra::test(server)]`. For
    /// WebSockets, a browser or another client.
    #[track_caller]
    pub fn address(&self) -> SocketAddr {
        self.address
            .expect("write `#[scafra::test(server)]` to start the test on a port")
    }

    /// Opens a web socket, with `#[scafra::test(server)]`. The error holds
    /// another answer than an open socket.
    ///
    /// ```ignore
    /// let mut chat = app.as_user("ada").socket("/chat").await?;
    /// chat.send_text("hello").await;
    /// assert_eq!(chat.receive_text().await.as_deref(), Some("ada: hello"));
    /// ```
    pub async fn socket(&self, path: &str) -> Result<TestSocket, Box<TestResponse>> {
        self.socket_with(path, &[]).await
    }

    /// As [`TestApp::socket`] with headers, such as `origin`.
    pub async fn socket_with(
        &self,
        path: &str,
        headers: &[(&'static str, &str)],
    ) -> Result<TestSocket, Box<TestResponse>> {
        use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Error};
        let address = self.address();
        let mut request = format!("ws://{address}{path}")
            .into_client_request()
            .unwrap_or_else(|error| panic!("`{path}` is not a valid path: {error}"));
        if let Some(user) = &self.user {
            let user = header::HeaderValue::from_bytes(&encode(user))
                .unwrap_or_else(|_| panic!("the name of the user is not valid"));
            request.headers_mut().insert(TEST_USER, user);
        }
        for (name, value) in headers {
            let value = header::HeaderValue::from_str(value)
                .unwrap_or_else(|_| panic!("the value of `{name}` is not valid"));
            request.headers_mut().insert(*name, value);
        }
        let stream = tokio::net::TcpStream::connect(address)
            .await
            .unwrap_or_else(|error| panic!("the application does not answer: {error}"));
        match tokio_tungstenite::client_async(request, stream).await {
            Ok((socket, _)) => Ok(TestSocket(socket)),
            Err(Error::Http(response)) => {
                let (parts, body) = response.into_parts();
                Err(Box::new(TestResponse {
                    status: parts.status,
                    headers: parts.headers,
                    body: body.unwrap_or_default().into(),
                }))
            }
            Err(error) => panic!("the web socket could not be opened: {error}"),
        }
    }

    /// What the test macro calls for an argument.
    #[doc(hidden)]
    #[track_caller]
    pub fn argument<T: Clone + Send + Sync + 'static, Q: 'static>(&self) -> T {
        match crate::__private::take::<(T,), Q>(&self.context) {
            Some((component,)) => component,
            None => panic!(
                "the graph has no `{}` for this test",
                std::any::type_name::<T>()
            ),
        }
    }

    /// Something that an extension keeps for tests, such as the `Outbox` of
    /// `scafra-mail`.
    #[track_caller]
    pub fn shared<T: Clone + Send + Sync + 'static>(&self) -> T {
        match self.context.runtime().get::<T>() {
            Some(shared) => shared,
            None => panic!(
                "no extension of this application keeps a `{}`",
                std::any::type_name::<T>()
            ),
        }
    }

    /// Fails when modules with `scafra::boundary!()` need each other in a
    /// circle.
    #[track_caller]
    pub fn assert_no_module_cycle(&self) {
        if let Some(cycle) = self.explanation.and_then(GraphExplanation::module_cycle) {
            panic!("the modules need each other: {}", cycle.join(" -> "));
        }
    }

    /// The application for a client that calls Tower services, such as those of
    /// gRPC. Calls come from the user of [`TestApp::as_user`].
    pub fn service(&self) -> axum::Router {
        match &self.user {
            Some(user) => axum::Router::new()
                .fallback_service(self.router.clone())
                .layer(axum::Extension(user.clone())),
            None => self.router.clone(),
        }
    }

    /// The application as a Tower service, for tests that need more.
    pub fn router(&self) -> axum::Router {
        self.router.clone()
    }

    #[doc(hidden)]
    pub fn stopper(&self) -> Self {
        self.clone()
    }

    /// Runs the shutdown functions and closes resources. The test macro does
    /// it after the test.
    pub async fn stop(self) {
        let stop = self
            .stop
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(stop) = stop {
            stop.await;
        }
    }
}

/// What a browser remembers.
#[derive(Debug, Clone, Default)]
struct Cookies(Arc<Mutex<std::collections::BTreeMap<String, String>>>);

impl Cookies {
    fn header(&self) -> Option<header::HeaderValue> {
        let cookies = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let cookies = cookies
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect::<Vec<_>>();
        (!cookies.is_empty())
            .then(|| header::HeaderValue::try_from(cookies.join("; ")).ok())
            .flatten()
    }

    fn keep(&self, headers: &HeaderMap) {
        let mut cookies = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        for cookie in headers.get_all(header::SET_COOKIE) {
            let mut parts = cookie.to_str().unwrap_or_default().split(';');
            let Some((name, value)) = parts.next().and_then(|part| part.split_once('=')) else {
                continue;
            };
            if parts.any(|part| part.trim().eq_ignore_ascii_case("max-age=0")) {
                cookies.remove(name);
            } else {
                cookies.insert(name.to_owned(), value.to_owned());
            }
        }
    }
}

/// A request that is sent when it is awaited.
pub struct TestRequest {
    #[cfg_attr(not(feature = "openapi"), allow(dead_code))]
    contract: Contract,
    router: axum::Router,
    cookies: Option<Cookies>,
    address: Option<SocketAddr>,
    request: Request<Body>,
}

impl TestRequest {
    /// Adds a header.
    pub fn header(mut self, name: &str, value: &str) -> Self {
        let name = header::HeaderName::try_from(name)
            .unwrap_or_else(|_| panic!("`{name}` is not a valid header name"));
        let value = header::HeaderValue::try_from(value)
            .unwrap_or_else(|_| panic!("the value of `{name}` is not valid"));
        self.request.headers_mut().append(name, value);
        self
    }

    /// Sends a value as JSON.
    pub fn json(mut self, value: &impl Serialize) -> Self {
        let body = serde_json::to_vec(value)
            .unwrap_or_else(|error| panic!("the request cannot be written as JSON: {error}"));
        self.request.headers_mut().insert(
            header::CONTENT_TYPE,
            header::HeaderValue::from_static("application/json"),
        );
        *self.request.body_mut() = Body::from(body);
        self
    }

    /// Sends the fields of a form.
    pub fn form(mut self, fields: &[(&str, &str)]) -> Self {
        let encode = |text: &str| {
            text.bytes().fold(String::new(), |mut encoded, byte| {
                if byte.is_ascii_alphanumeric() || b"-_.*".contains(&byte) {
                    encoded.push(char::from(byte));
                } else {
                    encoded.push_str(&format!("%{byte:02X}"));
                }
                encoded
            })
        };
        let body = fields
            .iter()
            .map(|(name, value)| format!("{}={}", encode(name), encode(value)))
            .collect::<Vec<_>>()
            .join("&");
        self.request.headers_mut().insert(
            header::CONTENT_TYPE,
            header::HeaderValue::from_static("application/x-www-form-urlencoded"),
        );
        *self.request.body_mut() = Body::from(body);
        self
    }

    /// Sends any body.
    pub fn body(mut self, body: impl Into<Body>) -> Self {
        *self.request.body_mut() = body.into();
        self
    }
}

impl std::future::IntoFuture for TestRequest {
    type Output = TestResponse;
    type IntoFuture = Pin<Box<dyn Future<Output = TestResponse> + Send>>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(async move {
            #[cfg(feature = "openapi")]
            let asked = (
                self.request.method().clone(),
                self.request.uri().path().to_owned(),
            );
            let response = match self.address {
                Some(address) => send(address, self.request)
                    .await
                    .unwrap_or_else(|error| panic!("the request failed: {error}")),
                None => match self.router.oneshot(self.request).await {
                    Ok(response) => response,
                    Err(error) => match error {},
                },
            };
            let (parts, body) = response.into_parts();
            if let Some(cookies) = &self.cookies {
                cookies.keep(&parts.headers);
            }
            let body = to_bytes(body, BODY_LIMIT)
                .await
                .unwrap_or_else(|error| panic!("the response could not be read: {error}"));
            #[cfg(feature = "openapi")]
            if let Some(document) = &self.contract {
                compare(document, asked, &parts, &body);
            }
            TestResponse {
                status: parts.status,
                headers: parts.headers,
                body,
            }
        })
    }
}

#[cfg(feature = "openapi")]
fn compare(
    document: &serde_json::Value,
    (method, path): (Method, String),
    answer: &axum::http::response::Parts,
    body: &[u8],
) {
    let problems = crate::web::openapi::check(
        document,
        crate::web::openapi::Answer {
            method: method.as_str(),
            path: &path,
            status: answer.status.as_u16(),
            content_type: answer
                .headers
                .get(header::CONTENT_TYPE)
                .and_then(|value| value.to_str().ok()),
            body,
        },
    );
    assert!(
        problems.is_empty(),
        "the answer {} to {method} {path} does not fit the OpenAPI document:\n  {}\n{}",
        answer.status.as_u16(),
        problems.join("\n  "),
        String::from_utf8_lossy(body)
    );
}

/// The client's end of a web socket. See [`TestApp::socket`].
#[derive(Debug)]
pub struct TestSocket(tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>);

impl TestSocket {
    /// Sends a text.
    pub async fn send_text(&mut self, text: impl Into<String>) {
        use futures_util::SinkExt;
        let message = tokio_tungstenite::tungstenite::Message::text(text.into());
        if let Err(error) = self.0.send(message).await {
            panic!("the message could not be sent: {error}");
        }
    }

    /// Sends a value as JSON.
    pub async fn send_json(&mut self, value: &impl Serialize) {
        let text = serde_json::to_string(value)
            .unwrap_or_else(|error| panic!("the message cannot be written as JSON: {error}"));
        self.send_text(text).await;
    }

    /// The next text. `None` when the application has closed the socket.
    pub async fn receive_text(&mut self) -> Option<String> {
        use futures_util::StreamExt;
        use tokio_tungstenite::tungstenite::Message;
        loop {
            match self.0.next().await? {
                Ok(Message::Text(text)) => return Some(text.as_str().to_owned()),
                Ok(Message::Close(_)) | Err(_) => return None,
                Ok(_) => {}
            }
        }
    }

    /// The next message as a value. `None` when the socket is closed.
    pub async fn receive_json<T: DeserializeOwned>(&mut self) -> Option<T> {
        let text = self.receive_text().await?;
        Some(serde_json::from_str(&text).unwrap_or_else(|error| panic!("{error} in: {text}")))
    }
}

type SendError = Box<dyn std::error::Error + Send + Sync>;

/// Sends a request on a connection of its own.
async fn send(address: SocketAddr, mut request: Request<Body>) -> Result<Response, SendError> {
    let stream = tokio::net::TcpStream::connect(address).await?;
    let (mut sender, connection) =
        hyper::client::conn::http1::handshake(hyper_util::rt::TokioIo::new(stream)).await?;
    tokio::spawn(connection);
    let host = header::HeaderValue::try_from(address.to_string())?;
    request.headers_mut().entry(header::HOST).or_insert(host);
    Ok(sender.send_request(request).await?.map(Body::new))
}

/// Carries the user of a test over the port. Only the server of a test reads it.
const TEST_USER: &str = "x-scafra-test-user";

/// Header values cannot hold every name, so the bytes are written as hex.
fn encode(user: &crate::web::TestUser) -> Vec<u8> {
    serde_json::json!([user.name, user.roles, user.scopes, user.tenant])
        .to_string()
        .bytes()
        .flat_map(|byte| format!("{byte:02x}").into_bytes())
        .collect()
}

fn decode(value: &header::HeaderValue) -> Option<crate::web::TestUser> {
    let text = value.to_str().ok()?;
    let bytes = (0..text.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(text.get(index..index + 2)?, 16).ok())
        .collect::<Option<Vec<_>>>()?;
    let (name, roles, scopes, tenant) = serde_json::from_slice(&bytes).ok()?;
    Some(crate::web::TestUser {
        name,
        roles,
        scopes,
        tenant,
    })
}

/// Reads the user of a test in front of the application.
fn with_test_users(router: axum::Router) -> axum::Router {
    axum::Router::new().fallback_service(tower::service_fn(move |mut request: Request<Body>| {
        if let Some(user) = request
            .headers_mut()
            .remove(TEST_USER)
            .and_then(|value| decode(&value))
        {
            request.extensions_mut().insert(user);
        }
        router.clone().oneshot(request)
    }))
}

/// Starts the application on a free port.
async fn listen(router: FinalizedRouter) -> (SocketAddr, ShutdownHandle) {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap_or_else(|error| panic!("no port could be opened: {error}"));
    let address = listener
        .local_addr()
        .unwrap_or_else(|error| panic!("the port has no address: {error}"));
    let (stop, stopped) = shutdown_channel();
    tokio::spawn(serve_finalized_listener_with_shutdown(
        listener,
        router.map(with_test_users),
        stopped,
        ShutdownPolicy::default(),
    ));
    (address, stop)
}

/// The answer to a [`TestRequest`].
#[derive(Debug, Clone)]
pub struct TestResponse {
    /// The status.
    pub status: StatusCode,
    /// The headers.
    pub headers: HeaderMap,
    /// The body.
    pub body: Bytes,
}

impl TestResponse {
    /// Fails with the body in the message when the status is another one.
    #[track_caller]
    pub fn assert_status(self, expected: u16) -> Self {
        assert_eq!(
            self.status.as_u16(),
            expected,
            "unexpected status with body: {}",
            self.text()
        );
        self
    }

    /// The body as a value. Fails when it is another type.
    #[track_caller]
    pub fn json<T: DeserializeOwned>(&self) -> T {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|error| panic!("{error} in body: {}", self.text()))
    }

    /// The body as text.
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// The first value of a header.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|value| value.to_str().ok())
    }
}

/// Used by `#[scafra::test]`.
#[doc(hidden)]
pub fn block_on<F: Future>(test: F) -> F::Output {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("a Tokio runtime can be created")
        .block_on(test)
}

/// Used by `#[scafra::test]`. Reads the profile `test`.
#[doc(hidden)]
pub fn context(manifest_dir: &str, values: Vec<(&str, String)>) -> GraphContext {
    let loader = ConfigLoader::new().root(manifest_dir).profile("test");
    let loader = values.into_iter().fold(loader, |loader, (key, value)| {
        loader.override_value(key, value)
    });
    let context = GraphContext::for_test(loader);
    // The application would not start with them either.
    let unknown = context.loader().unknown_keys().unwrap_or_default();
    let unknown = unknown.iter().map(ToString::to_string).collect::<Vec<_>>();
    assert!(
        unknown.is_empty(),
        "the configuration is not valid:\n{}",
        unknown.join("\n")
    );
    context
}

/// Used by `#[scafra::test]`. Tests run at the same time, and each has an
/// application of its own.
#[doc(hidden)]
pub async fn within<F: Future>(context: &GraphContext, test: F) -> F::Output {
    scafra_foundation::current::within(Arc::clone(context.runtime()), test).await
}

/// Used by `#[scafra::test]`.
#[doc(hidden)]
pub async fn start<R: AsyncResourceSet>(
    context: GraphContext,
    settings: Vec<ConfigError>,
    boot: impl Future<Output = Result<Booted<R>, StartupError>>,
    server: bool,
) -> TestApp {
    let problems = settings
        .iter()
        .flat_map(ConfigError::report)
        .collect::<Vec<_>>();
    assert!(
        settings.is_empty(),
        "the configuration is not valid:\n{}",
        problems.join("\n")
    );
    let Booted {
        router,
        hooks,
        resources,
    } = match boot.await {
        Ok(application) => application,
        Err(StartupError::Config(error)) => {
            panic!(
                "the configuration is not valid:\n{}",
                error.report().join("\n")
            )
        }
        Err(error) => panic!(
            "the application could not start: {error}{}",
            crate::__private::causes(&error)
        ),
    };
    for (name, hook) in hooks.start {
        if let Err(error) = hook.await {
            panic!("`{name}` failed: {error}");
        }
    }
    let server = server || std::env::var("SCAFRA_TEST_SERVER").as_deref() == Ok("true");
    let (address, stop_server) = if server {
        let (address, stop) = listen(router.clone()).await;
        (Some(address), Some(stop))
    } else {
        (None, None)
    };
    for (name, hook) in hooks.ready {
        if let Err(error) = hook.await {
            panic!("`{name}` failed: {error}");
        }
    }
    let shutdown = hooks.shutdown;
    let application = context.clone();
    let explanation = context.explanation();
    let stop: Stop = Box::pin(async move {
        context.runtime().stop();
        if let Some(stop) = stop_server {
            let _ = stop.request_with_reason(ShutdownReason::ApplicationRequest);
        }
        for (name, hook) in shutdown {
            if let Err(error) = hook.await {
                panic!("`{name}` failed: {error}");
            }
        }
        if let Err(error) = resources
            .shutdown(
                ShutdownReason::ApplicationRequest,
                ShutdownPolicy::default(),
            )
            .await
        {
            panic!("the application could not stop: {error}");
        }
        context.end_test().await;
    });
    let app = TestApp {
        context: application,
        router: router.into_router(),
        user: None,
        cookies: None,
        address,
        explanation,
        contract: Contract::default(),
        stop: Arc::new(Mutex::new(Some(stop))),
    };
    #[cfg(feature = "openapi")]
    if std::env::var("SCAFRA_TEST_CONTRACT").as_deref() == Ok("true") {
        return app.with_contract();
    }
    app
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_test_user_crosses_a_port_whole() {
        let user = crate::web::TestUser {
            name: "ådå \"x\"".to_owned(),
            roles: vec!["clerk".to_owned()],
            scopes: vec!["orders:read".to_owned()],
            tenant: Some("north".to_owned()),
        };
        let value = header::HeaderValue::from_bytes(&encode(&user)).expect("a header");
        let read = decode(&value).expect("a user");
        assert_eq!(
            (read.name, read.roles, read.scopes, read.tenant),
            (user.name, user.roles, user.scopes, user.tenant)
        );
    }
}
