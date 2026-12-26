#![forbid(unsafe_code)]
#![warn(missing_docs)]
//! Settings from HashiCorp Vault and OpenBao.
//!
//! ```yaml
//! scafra:
//!   import:
//!     - vault:secret/data/shop
//! ```
//!
//! The address is that of the HTTP API: `secret/data/<name>` for version 2 of
//! the key-value store, and `secret/<name>` for version 1. Each field of the
//! secret is a setting, such as `data.url`.
//!
//! | Variable | Meaning |
//! |---|---|
//! | `VAULT_ADDR` | where Vault is, such as `https://vault.example.com:8200` |
//! | `VAULT_TOKEN`, or `VAULT_TOKEN_FILE` | the token, for example from the Vault agent |
//! | `VAULT_ROLE` | signs in as the service account of the pod instead |
//! | `VAULT_AUTH_PATH` | where that login is; `kubernetes` without it |
//! | `VAULT_NAMESPACE` | the namespace, in Vault Enterprise |
//! | `VAULT_CACERT` | a certificate authority to trust, as PEM |
//!
//! The settings are read once, when the application starts. Start it again
//! when a secret has changed.

use std::{env, error::Error, fs, time::Duration};

use scafra::config::ConfigImport;
use serde_json::{json, Value};

type Failure = Box<dyn Error + Send + Sync>;

/// The token of the pod, which Kubernetes puts there.
const SERVICE_ACCOUNT: &str = "/var/run/secrets/kubernetes.io/serviceaccount/token";

scafra::config::inventory::submit! {
    ConfigImport { scheme: "vault", load }
}

scafra::module!();

/// Reads a secret, such as `secret/data/shop`.
fn load(path: &str) -> Result<Value, Failure> {
    let path = path.trim_matches('/').to_owned();
    if path.is_empty() || path.split('/').any(|part| part.is_empty() || part == "..") {
        return Err("write the path of a secret, such as `secret/data/shop`".into());
    }
    // The caller can be inside a runtime, which a client that blocks is not
    // allowed to be.
    std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(read(&path))
    })
    .join()
    .map_err(|_| "the secret could not be read")?
}

async fn read(path: &str) -> Result<Value, Failure> {
    let address = env::var("VAULT_ADDR").map_err(|_| "set `VAULT_ADDR`")?;
    let address = address.trim_end_matches('/');
    let mut client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        // A token must not follow to another place.
        .redirect(reqwest::redirect::Policy::none());
    if let Ok(file) = env::var("VAULT_CACERT") {
        let pem = fs::read(&file).map_err(|error| format!("`{file}`: {error}"))?;
        client = client.add_root_certificate(reqwest::Certificate::from_pem(&pem)?);
    }
    let client = client.build()?;
    let token = token(&client, address).await?;
    let request = client
        .get(format!("{address}/v1/{path}"))
        .header("X-Vault-Token", token);
    let mut answer = send(request).await?;
    let mut data = answer["data"].take();
    // Version 2 of the store puts the secret beside what it knows about it.
    if data["metadata"].is_object() && data["data"].is_object() {
        data = data["data"].take();
    }
    if data.is_object() {
        Ok(data)
    } else {
        Err("there is no secret at this path".into())
    }
}

async fn token(client: &reqwest::Client, address: &str) -> Result<String, Failure> {
    if let Ok(token) = env::var("VAULT_TOKEN") {
        return Ok(token);
    }
    let from_file = |file: &str| {
        let text = fs::read_to_string(file).map_err(|error| format!("`{file}`: {error}"))?;
        Ok::<_, Failure>(text.trim().to_owned())
    };
    if let Ok(file) = env::var("VAULT_TOKEN_FILE") {
        return from_file(&file);
    }
    let role = env::var("VAULT_ROLE")
        .map_err(|_| "set `VAULT_TOKEN`, `VAULT_TOKEN_FILE` or `VAULT_ROLE`")?;
    let place = env::var("VAULT_AUTH_PATH").unwrap_or_else(|_| "kubernetes".to_owned());
    let login = json!({ "role": role, "jwt": from_file(SERVICE_ACCOUNT)? });
    let request = client
        .post(format!("{address}/v1/auth/{place}/login"))
        .json(&login);
    let answer = send(request).await?;
    let token = answer["auth"]["client_token"].as_str();
    Ok(token.ok_or("the login gave no token")?.to_owned())
}

async fn send(mut request: reqwest::RequestBuilder) -> Result<Value, Failure> {
    if let Ok(namespace) = env::var("VAULT_NAMESPACE") {
        request = request.header("X-Vault-Namespace", namespace);
    }
    let answer = request.send().await?;
    match answer.status().as_u16() {
        200..=299 => Ok(answer.json().await?),
        403 => Err("Vault does not let this token read it (403)".into()),
        404 => Err("there is no secret at this path (404)".into()),
        status => Err(format!("Vault answered with status {status}").into()),
    }
}
