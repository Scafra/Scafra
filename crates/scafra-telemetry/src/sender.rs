//! Sends requests to the collector.

use bytes::Bytes;
use http::{Request, Response};
use opentelemetry_http::{HttpClient, HttpError};

/// The exporters work on threads of their own, without a Tokio runtime. This
/// client does its work on the runtime of the application.
#[derive(Debug, Clone)]
pub(crate) struct Sender {
    client: reqwest::Client,
    runtime: tokio::runtime::Handle,
}

const TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

impl Sender {
    pub(crate) fn new() -> Result<Self, reqwest::Error> {
        Ok(Self {
            client: reqwest::Client::builder()
                .timeout(TIMEOUT)
                // The headers hold keys for this address only.
                .redirect(reqwest::redirect::Policy::none())
                .build()?,
            runtime: tokio::runtime::Handle::current(),
        })
    }
}

#[async_trait::async_trait]
impl HttpClient for Sender {
    async fn send_bytes(&self, request: Request<Bytes>) -> Result<Response<Bytes>, HttpError> {
        let request = reqwest::Request::try_from(request)?;
        let client = self.client.clone();
        self.runtime
            .spawn(async move {
                let mut response = client.execute(request).await?;
                let mut answer = Response::builder().status(response.status());
                if let Some(headers) = answer.headers_mut() {
                    *headers = std::mem::take(response.headers_mut());
                }
                Ok(answer.body(response.bytes().await?)?)
            })
            .await?
    }
}
