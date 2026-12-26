#![forbid(unsafe_code)]
#![warn(missing_docs)]
//! Settings from AWS Secrets Manager and the Parameter Store.
//!
//! ```yaml
//! scafra:
//!   import:
//!     - aws-parameters:/shop/production/
//!     - aws-secret:shop/production
//! ```
//!
//! - `aws-secret:<name>` is a secret with JSON. Each field is a setting, such as
//!   `data.url`.
//! - `aws-parameters:<path>` is every parameter below a path. The parameter
//!   `/shop/production/data/url` is the setting `data.url`.
//!
//! The region is `AWS_REGION` or `AWS_DEFAULT_REGION`. The credentials are those
//! in the environment, or the role of the pod, the task or the machine.
//! `AWS_ENDPOINT_URL` names another server, for tests.
//!
//! The settings are read once, when the application starts. Start it again
//! when they have changed.

use std::{env, error::Error, future::Future, time::Duration};

use object_store::aws::{AmazonS3Builder, AwsAuthorizer};
use scafra::config::ConfigImport;
use serde_json::{json, Map, Value};

type Failure = Box<dyn Error + Send + Sync>;

scafra::config::inventory::submit! {
    ConfigImport { scheme: "aws-secret", load: load_secret }
}

scafra::config::inventory::submit! {
    ConfigImport { scheme: "aws-parameters", load: load_parameters }
}

scafra::module!();

fn load_secret(name: &str) -> Result<Value, Failure> {
    let name = name.to_owned();
    outside(async move {
        let question = json!({ "SecretId": name });
        let answer = Service::new("secretsmanager")?
            .ask("secretsmanager.GetSecretValue", &question)
            .await?;
        let text = answer["SecretString"].as_str();
        let text = text.ok_or("the secret has bytes and no text")?;
        // The error of the parser would show a part of the secret.
        serde_json::from_str(text).map_err(|_| "the secret is not JSON".into())
    })
}

fn load_parameters(path: &str) -> Result<Value, Failure> {
    let path = format!("/{}/", path.trim_matches('/')).replace("//", "/");
    outside(async move {
        let service = Service::new("ssm")?;
        let mut settings = Map::new();
        let mut next = Value::Null;
        loop {
            let mut question = json!({
                "Path": path,
                "Recursive": true,
                "WithDecryption": true,
            });
            if !next.is_null() {
                question["NextToken"] = next;
            }
            let mut answer = service
                .ask("AmazonSSM.GetParametersByPath", &question)
                .await?;
            for parameter in answer["Parameters"].as_array().into_iter().flatten() {
                let (Some(name), Some(value)) =
                    (parameter["Name"].as_str(), parameter["Value"].as_str())
                else {
                    continue;
                };
                let name = name.strip_prefix(&*path).unwrap_or(name).replace('/', ".");
                settings.insert(name, value.into());
            }
            next = answer["NextToken"].take();
            if next.is_null() {
                break;
            }
        }
        if settings.is_empty() {
            return Err("there are no parameters below this path".into());
        }
        Ok(Value::Object(settings))
    })
}

/// The caller can be inside a runtime, which must not wait for this one.
fn outside(
    work: impl Future<Output = Result<Value, Failure>> + Send + 'static,
) -> Result<Value, Failure> {
    std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(work)
    })
    .join()
    .map_err(|_| "the settings could not be read")?
}

struct Service {
    name: &'static str,
    region: String,
    address: String,
    client: reqwest::Client,
}

impl Service {
    fn new(name: &'static str) -> Result<Self, Failure> {
        let region = env::var("AWS_REGION")
            .or_else(|_| env::var("AWS_DEFAULT_REGION"))
            .map_err(|_| "set `AWS_REGION`")?;
        let address = env::var("AWS_ENDPOINT_URL")
            .unwrap_or_else(|_| format!("https://{name}.{region}.amazonaws.com"));
        Ok(Self {
            name,
            address: format!("{}/", address.trim_end_matches('/')),
            region,
            client: reqwest::Client::builder()
                .timeout(Duration::from_secs(10))
                .redirect(reqwest::redirect::Policy::none())
                .build()?,
        })
    }

    async fn ask(&self, target: &str, question: &Value) -> Result<Value, Failure> {
        // The bucket is never asked. The builder knows every place that
        // credentials can be.
        let credentials = AmazonS3Builder::from_env()
            .with_bucket_name("unused")
            .with_region(&self.region)
            .build()
            .map_err(|_| "the settings of AWS in the environment are not valid")?;
        let credentials = credentials
            .credentials()
            .get_credential()
            .await
            .map_err(|_| "there are no credentials for AWS")?;
        let body = question.to_string();
        let mut request = http::Request::post(&self.address)
            .header("content-type", "application/x-amz-json-1.1")
            .header("x-amz-target", target)
            .body(body.clone().into())?;
        AwsAuthorizer::new(&credentials, self.name, &self.region)
            .try_authorize(&mut request, None)?;
        let answer = self
            .client
            .post(&self.address)
            .headers(request.headers().clone())
            .body(body)
            .send()
            .await?;
        let status = answer.status();
        let answer: Value = answer.json().await?;
        if status.is_success() {
            return Ok(answer);
        }
        // Such as `ResourceNotFoundException` or `AccessDeniedException`.
        let kind = answer["__type"].as_str().unwrap_or("no reason");
        let kind = kind.rsplit('#').next().unwrap_or(kind);
        Err(format!("AWS answered with status {}: {kind}", status.as_u16()).into())
    }
}
