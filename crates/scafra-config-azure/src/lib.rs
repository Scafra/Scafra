#![forbid(unsafe_code)]
#![warn(missing_docs)]
//! Settings from Azure Key Vault.
//!
//! ```yaml
//! scafra:
//!   import:
//!     - azure-secrets:my-vault
//! ```
//!
//! Every secret of the vault that is enabled is a setting. A name there cannot
//! have a dot, so two hyphens are one: `data--url` is the setting `data.url`, as
//! in ASP.NET Core. The identity needs the role _Key Vault Secrets User_.
//!
//! The first of these that the environment has is used to sign in:
//!
//! | Variable | Meaning |
//! |---|---|
//! | `AZURE_FEDERATED_TOKEN_FILE`, `AZURE_CLIENT_ID`, `AZURE_TENANT_ID` | the workload identity of a pod in Kubernetes |
//! | `AZURE_CLIENT_SECRET`, `AZURE_CLIENT_ID`, `AZURE_TENANT_ID` | an application with a secret |
//! | `IDENTITY_ENDPOINT`, `IDENTITY_HEADER` | the managed identity in App Service and Container Apps |
//! | none of them | the managed identity of the virtual machine |
//!
//! `AZURE_CLIENT_ID` selects one of several managed identities.
//! `AZURE_KEYVAULT_URL` names another address of the vault, such as one in another
//! cloud, `AZURE_KEYVAULT_RESOURCE` is then what the token is for, and
//! `AZURE_AUTHORITY_HOST` where it comes from. `AZURE_KEYVAULT_CACERT` is a file
//! with one more certificate authority to trust.
//!
//! The settings are read once, when the application starts. Start it again
//! when they have changed.

use std::{env, error::Error, fs, future::Future, time::Duration};

use reqwest::Url;
use scafra::config::ConfigImport;
use serde_json::{Map, Value};

type Failure = Box<dyn Error + Send + Sync>;

const VERSION: &str = "7.4";

scafra::config::inventory::submit! {
    ConfigImport { scheme: "azure-secrets", load }
}

scafra::module!();

fn load(vault: &str) -> Result<Value, Failure> {
    let is_name = |character: char| character.is_ascii_alphanumeric() || character == '-';
    if vault.is_empty() || !vault.chars().all(is_name) {
        return Err("write the name of a vault, such as `azure-secrets:my-vault`".into());
    }
    let address = variable("AZURE_KEYVAULT_URL")
        .unwrap_or_else(|| format!("https://{vault}.vault.azure.net"));
    outside(async move { read(&Url::parse(&address)?).await })
}

async fn read(vault: &Url) -> Result<Value, Failure> {
    let client = client()?;
    let token = token(&client).await?;
    let ask = |address: Url| {
        let request = client.get(address).bearer_auth(&token);
        async move { send(request, "the vault").await }
    };
    let mut settings = Map::new();
    let mut next = Some(vault.join(&format!("secrets?api-version={VERSION}"))?);
    while let Some(page) = next.take() {
        let answer = ask(page).await?;
        for secret in answer["value"].as_array().into_iter().flatten() {
            let id = Url::parse(secret["id"].as_str().unwrap_or_default())?;
            let name = id.path().strip_prefix("/secrets/").unwrap_or_default();
            if secret["attributes"]["enabled"] == false || name.is_empty() {
                continue;
            }
            let address = vault.join(&format!("secrets/{name}?api-version={VERSION}"))?;
            if let Some(value) = ask(address).await?["value"].as_str() {
                settings.insert(name.replace("--", "."), value.into());
            }
        }
        next = answer["nextLink"].as_str().map(Url::parse).transpose()?;
        // The token is for this vault, and not for where an answer points.
        if next
            .as_ref()
            .is_some_and(|next| next.origin() != vault.origin())
        {
            return Err("the vault points to another server".into());
        }
    }
    if settings.is_empty() {
        return Err("there are no secrets in this vault".into());
    }
    Ok(Value::Object(settings))
}

async fn token(client: &reqwest::Client) -> Result<String, Failure> {
    let resource =
        variable("AZURE_KEYVAULT_RESOURCE").unwrap_or_else(|| "https://vault.azure.net".to_owned());
    let id = variable("AZURE_CLIENT_ID");
    let assertion = variable("AZURE_FEDERATED_TOKEN_FILE")
        .map(|file| fs::read_to_string(&file).map_err(|error| format!("`{file}`: {error}")))
        .transpose()?;
    let secret = variable("AZURE_CLIENT_SECRET");
    let request = if assertion.is_some() || secret.is_some() {
        let tenant = variable("AZURE_TENANT_ID").ok_or("set `AZURE_TENANT_ID`")?;
        let id = id.ok_or("set `AZURE_CLIENT_ID`")?;
        let host = variable("AZURE_AUTHORITY_HOST")
            .unwrap_or_else(|| "https://login.microsoftonline.com".to_owned());
        let scope = format!("{resource}/.default");
        let mut form = vec![
            ("grant_type", "client_credentials"),
            ("client_id", &id),
            ("scope", &scope),
        ];
        match (&assertion, &secret) {
            (Some(assertion), _) => form.extend([
                (
                    "client_assertion_type",
                    "urn:ietf:params:oauth:client-assertion-type:jwt-bearer",
                ),
                ("client_assertion", assertion.trim()),
            ]),
            (None, Some(secret)) => form.push(("client_secret", secret)),
            (None, None) => {}
        }
        let host = host.trim_end_matches('/');
        client
            .post(format!("{host}/{tenant}/oauth2/v2.0/token"))
            .form(&form)
    } else {
        let mut question = vec![("resource", resource)];
        question.extend(id.map(|id| ("client_id", id)));
        match (variable("IDENTITY_ENDPOINT"), variable("IDENTITY_HEADER")) {
            (Some(endpoint), Some(header)) => client
                .get(endpoint)
                .header("X-IDENTITY-HEADER", header)
                .query(&[("api-version", "2019-08-01")])
                .query(&question),
            _ => client
                .get("http://169.254.169.254/metadata/identity/oauth2/token")
                .header("Metadata", "true")
                .query(&[("api-version", "2018-02-01")])
                .query(&question),
        }
    };
    let answer = send(request, "the sign-in at Azure").await?;
    let token = answer["access_token"].as_str();
    Ok(token
        .ok_or("the sign-in at Azure gave no token")?
        .to_owned())
}

fn variable(name: &str) -> Option<String> {
    env::var(name).ok().filter(|value| !value.is_empty())
}

async fn send(request: reqwest::RequestBuilder, who: &str) -> Result<Value, Failure> {
    let answer = request
        .send()
        .await
        .map_err(|error| format!("{who} does not answer: {}", error.without_url()))?;
    match answer.status().as_u16() {
        200..=299 => Ok(answer.json().await?),
        status @ (401 | 403) => Err(format!("{who} refuses this identity ({status})").into()),
        status => Err(format!("{who} answered with status {status}").into()),
    }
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

fn client() -> Result<reqwest::Client, Failure> {
    // A token must not follow to another place.
    let mut client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none());
    if let Some(file) = variable("AZURE_KEYVAULT_CACERT") {
        let pem = fs::read(&file).map_err(|error| format!("`{file}`: {error}"))?;
        client = client.add_root_certificate(reqwest::Certificate::from_pem(&pem)?);
    }
    Ok(client.build()?)
}
