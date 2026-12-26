#![forbid(unsafe_code)]
#![warn(missing_docs)]
//! Settings from Google Secret Manager.
//!
//! ```yaml
//! scafra:
//!   import:
//!     - google-secret:my-project/shop
//! ```
//!
//! The newest version of the secret is read, and it is JSON. Each field is a
//! setting, such as `data.url`. Write `google-secret:my-project/shop/3` for one
//! version. The service account needs the role _Secret Manager Secret Accessor_.
//!
//! It signs in with the key of a service account in the file that
//! `GOOGLE_APPLICATION_CREDENTIALS` names, or as the service account of the pod or
//! the machine. `GOOGLE_SECRET_MANAGER_URL` names another server, for tests or a
//! region.
//!
//! The settings are read once, when the application starts. Start it again
//! when they have changed.

use std::{
    env,
    error::Error,
    fs,
    future::Future,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use scafra::config::ConfigImport;
use serde_json::{json, Value};

type Failure = Box<dyn Error + Send + Sync>;

scafra::config::inventory::submit! {
    ConfigImport { scheme: "google-secret", load }
}

scafra::module!();

fn load(name: &str) -> Result<Value, Failure> {
    let path = path(name)?;
    outside(async move {
        let address = variable("GOOGLE_SECRET_MANAGER_URL")
            .unwrap_or_else(|| "https://secretmanager.googleapis.com".to_owned());
        let client = client()?;
        let token = token(&client).await?;
        let request = client
            .get(format!("{}/v1/{path}", address.trim_end_matches('/')))
            .bearer_auth(token);
        let answer = send(request, "Google Secret Manager").await?;
        let data = answer["payload"]["data"].as_str();
        let data = STANDARD.decode(data.ok_or("the secret is empty")?)?;
        // The error of the parser would show a part of the secret.
        let value: Value = serde_json::from_slice(&data).map_err(|_| "the secret is not JSON")?;
        if value.is_object() {
            Ok(value)
        } else {
            Err("the secret is not an object in JSON".into())
        }
    })
}

/// `my-project/shop` as the API writes it.
fn path(name: &str) -> Result<String, Failure> {
    let is_name = |part: &str| {
        let is_part = |letter: char| letter.is_ascii_alphanumeric() || "-_:.".contains(letter);
        !part.is_empty() && part != "." && part != ".." && part.chars().all(is_part)
    };
    let parts: Vec<_> = name.split('/').collect();
    let (project, secret, version) = match parts[..] {
        [project, secret] => (project, secret, "latest"),
        [project, secret, version] => (project, secret, version),
        _ => ("", "", ""),
    };
    if ![project, secret, version].into_iter().all(is_name) {
        return Err("write the project and the secret, such as `my-project/shop`".into());
    }
    Ok(format!(
        "projects/{project}/secrets/{secret}/versions/{version}:access"
    ))
}

async fn token(client: &reqwest::Client) -> Result<String, Failure> {
    let request = match variable("GOOGLE_APPLICATION_CREDENTIALS") {
        Some(file) => {
            let text = fs::read_to_string(&file).map_err(|error| format!("`{file}`: {error}"))?;
            let key: Value =
                serde_json::from_str(&text).map_err(|_| format!("`{file}` is not JSON"))?;
            let place = key["token_uri"]
                .as_str()
                .unwrap_or("https://oauth2.googleapis.com/token");
            let form = [
                ("grant_type", "urn:ietf:params:oauth:grant-type:jwt-bearer"),
                ("assertion", &assertion(&key, place)?),
            ];
            client.post(place).form(&form)
        }
        None => {
            let host = variable("GCE_METADATA_HOST")
                .unwrap_or_else(|| "metadata.google.internal".to_owned());
            client
                .get(format!(
                    "http://{host}/computeMetadata/v1/instance/service-accounts/default/token"
                ))
                .header("Metadata-Flavor", "Google")
        }
    };
    let answer = send(request, "the sign-in at Google").await?;
    let token = answer["access_token"].as_str();
    Ok(token
        .ok_or("the sign-in at Google gave no token")?
        .to_owned())
}

/// Shows that the application has the key of the service account.
fn assertion(key: &Value, place: &str) -> Result<String, Failure> {
    let (Some(account), Some(secret)) = (key["client_email"].as_str(), key["private_key"].as_str())
    else {
        return Err(
            "only the key of a service account can be used in `GOOGLE_APPLICATION_CREDENTIALS`"
                .into(),
        );
    };
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let claims = json!({
        "iss": account,
        "aud": place,
        "scope": "https://www.googleapis.com/auth/cloud-platform",
        "iat": now,
        "exp": now + 600,
    });
    let mut header = Header::new(Algorithm::RS256);
    header.kid = key["private_key_id"].as_str().map(str::to_owned);
    let secret = EncodingKey::from_rsa_pem(secret.as_bytes())
        .map_err(|_| "the private key of the service account cannot be read")?;
    Ok(jsonwebtoken::encode(&header, &claims, &secret)?)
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
        status @ (401 | 403) => Err(format!("{who} refuses this account ({status})").into()),
        404 => Err("there is no secret with this name (404)".into()),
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
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none());
    Ok(client.build()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_cannot_leave_its_place() {
        assert_eq!(
            path("shop/data").unwrap(),
            "projects/shop/secrets/data/versions/latest:access"
        );
        assert!(path("shop/data/3").unwrap().ends_with("/versions/3:access"));
        for wrong in ["", "shop", "shop/", "../x", "a/b?c", "a/b/c/d", "a/b%2F"] {
            assert!(path(wrong).is_err(), "{wrong}");
        }
    }
}
