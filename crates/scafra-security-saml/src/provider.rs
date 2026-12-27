//! What is asked of the identity provider.

use std::{io::Write as _, sync::Arc, time::Duration};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use chrono::{DateTime, SecondsFormat, Utc};
use flate2::{write::DeflateEncoder, Compression};
use ring::rand::{SecureRandom, SystemRandom};
use scafra::{extension::Extension, prelude::*};
use serde::{Deserialize, Serialize};
use tokio::{
    sync::{Mutex, OnceCell},
    time::Instant,
};
use x509_parser::pem::Pem;

use crate::{
    answer::{self, Expected},
    metadata::{self, attribute, IdentityProvider},
    xml::Key,
    Assertion, SamlSettings,
};

/// Metadata is read again after this time.
const FRESH: Duration = Duration::from_secs(12 * 3600);
/// And after this one, when an answer has an unknown signature. Somebody with
/// wrong answers cannot make us ask all the time.
const AGAIN: Duration = Duration::from_secs(60);
const LARGEST_METADATA: usize = 1024 * 1024;

/// The identity provider, with its address and keys.
#[derive(Clone)]
pub struct Saml(Arc<State>);

struct State {
    settings: SamlSettings,
    http: reqwest::Client,
    clock: Clock,
    extension: Extension,
    /// The address of the metadata of the Keycloak for development.
    started: OnceCell<String>,
    known: Mutex<Option<(Instant, Arc<IdentityProvider>)>>,
}

impl std::fmt::Debug for Saml {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Saml")
            .field("metadata", &self.0.settings.metadata)
            .field("issuer", &self.0.settings.issuer)
            .finish_non_exhaustive()
    }
}

/// Why a login at the provider failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SamlError {
    /// The section `saml` of the configuration is not valid.
    #[error("{0}")]
    Settings(String),
    /// The metadata of the provider cannot be used.
    #[error("the identity provider could not be used: {0}")]
    Provider(String),
    /// The browser came back with something that does not belong to its login.
    #[error("the login is not valid: {0}")]
    Invalid(String),
}

impl From<SamlError> for AppError {
    fn from(error: SamlError) -> Self {
        match error {
            SamlError::Invalid(reason) => {
                tracing::warn!(%reason, "a login was refused");
                Self::Problem(
                    Problem::new(400, "login_not_valid")
                        .detail("The login could not be completed. Please try again."),
                )
            }
            SamlError::Provider(reason) => {
                tracing::error!(%reason, "the provider of logins does not work");
                Self::Problem(
                    Problem::new(502, "login_unavailable")
                        .detail("The login does not work right now. Please try again later."),
                )
            }
            error => Self::internal(error),
        }
    }
}

/// A login that the browser must bring an answer to.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Pending {
    pub(crate) id: String,
    /// Where the user wanted to go.
    pub(crate) next: String,
}

/// The names of this application for the provider.
pub(crate) struct Own {
    pub(crate) entity: String,
    pub(crate) answers_to: String,
}

fn provider(error: impl std::fmt::Display) -> SamlError {
    SamlError::Provider(error.to_string())
}

impl Saml {
    pub(crate) fn settings(&self) -> &SamlSettings {
        &self.0.settings
    }

    fn now(&self) -> DateTime<Utc> {
        self.0.clock.now().into()
    }

    /// `host` is used when `saml.address` is not set, as in development.
    pub(crate) fn own(&self, host: Option<&str>) -> Result<Own, SamlError> {
        let settings = &self.0.settings;
        let base = match (&settings.address, host) {
            (Some(address), _) => address.trim_end_matches('/').to_owned(),
            (None, Some(host)) => format!("http://{host}"),
            (None, None) => return Err(SamlError::Settings("set `saml.address`".to_owned())),
        };
        let entity = if has_provider(settings) {
            let entity = settings.entity_id.clone();
            entity.unwrap_or_else(|| format!("{base}/login/saml/metadata"))
        } else {
            crate::dev::entity(settings, &self.0.extension)
        };
        Ok(Own {
            entity,
            answers_to: format!("{base}{}", scafra_session::SAML_CALLBACK),
        })
    }

    async fn provider(&self, again: bool) -> Result<Arc<IdentityProvider>, SamlError> {
        let mut known = self.0.known.lock().await;
        if let Some((read, provider)) = &*known {
            if read.elapsed() < if again { AGAIN } else { FRESH } {
                return Ok(Arc::clone(provider));
            }
        }
        let read = self.read().await;
        let provider = match (read, &*known) {
            (Ok(provider), _) => Arc::new(provider),
            // The old keys are better than no login.
            (Err(error), Some((_, old))) => {
                tracing::warn!(%error, "the metadata could not be read again");
                Arc::clone(old)
            }
            (Err(error), None) => return Err(error),
        };
        *known = Some((Instant::now(), Arc::clone(&provider)));
        Ok(provider)
    }

    async fn read(&self) -> Result<IdentityProvider, SamlError> {
        let State {
            settings,
            extension,
            started,
            ..
        } = &*self.0;
        let issuer = settings.issuer.as_deref();
        if !has_provider(settings) {
            let start = || crate::dev::start(settings, extension);
            let address = started.get_or_try_init(start).await?;
            let metadata = self.fetch(address).await?;
            return metadata::read(&metadata, None, self.now()).map_err(provider);
        }
        let Some(place) = &settings.metadata else {
            return by_hand(settings);
        };
        let metadata = if place.contains("://") {
            self.fetch(place).await?
        } else {
            let read = tokio::fs::read_to_string(place).await;
            read.map_err(|error| {
                SamlError::Settings(format!("saml.metadata: `{place}` cannot be read: {error}"))
            })?
        };
        metadata::read(&metadata, issuer, self.now()).map_err(provider)
    }

    async fn fetch(&self, address: &str) -> Result<String, SamlError> {
        let answer = self.0.http.get(address).send().await;
        let mut answer = answer
            .and_then(reqwest::Response::error_for_status)
            .map_err(provider)?;
        let mut content = Vec::new();
        while let Some(part) = answer.chunk().await.map_err(provider)? {
            content.extend_from_slice(&part);
            if content.len() > LARGEST_METADATA {
                return Err(provider("the metadata is too large"));
            }
        }
        String::from_utf8(content).map_err(provider)
    }

    /// Where to send the browser, and what it must bring back.
    pub(crate) async fn begin(
        &self,
        host: Option<&str>,
        next: String,
    ) -> Result<(String, Pending), SamlError> {
        let own = self.own(host)?;
        let provider = self.provider(false).await?;
        let mut random = [0_u8; 20];
        let filled = SystemRandom::new().fill(&mut random);
        filled.map_err(|_| SamlError::Provider("there is no randomness".to_owned()))?;
        // An ID in XML begins with a letter or this.
        let mut id = "_".to_owned();
        for byte in random {
            id.push_str(&format!("{byte:02x}"));
        }
        let request = format!(
            "<samlp:AuthnRequest xmlns:samlp=\"urn:oasis:names:tc:SAML:2.0:protocol\" \
             xmlns:saml=\"urn:oasis:names:tc:SAML:2.0:assertion\" ID=\"{id}\" Version=\"2.0\" \
             IssueInstant=\"{}\" Destination=\"{}\" AssertionConsumerServiceURL=\"{}\" \
             ProtocolBinding=\"urn:oasis:names:tc:SAML:2.0:bindings:HTTP-POST\">\
             <saml:Issuer>{}</saml:Issuer></samlp:AuthnRequest>",
            self.now().to_rfc3339_opts(SecondsFormat::Secs, true),
            attribute(&provider.login),
            attribute(&own.answers_to),
            attribute(&own.entity),
        );
        let mut small = DeflateEncoder::new(Vec::new(), Compression::default());
        let small = small
            .write_all(request.as_bytes())
            .and_then(|()| small.finish())
            .map_err(|error| SamlError::Provider(error.to_string()))?;
        let mut address = reqwest::Url::parse(&provider.login)
            .map_err(|error| SamlError::Provider(format!("its address is not one: {error}")))?;
        address
            .query_pairs_mut()
            .append_pair("SAMLRequest", &STANDARD.encode(small));
        Ok((address.into(), Pending { id, next }))
    }

    /// Checks an answer. Answers with what it says, and the ID of the login.
    pub(crate) async fn complete(
        &self,
        host: Option<&str>,
        answer: &str,
        requests: &[String],
    ) -> Result<(Assertion, String), SamlError> {
        let invalid = |reason: &dyn std::fmt::Display| SamlError::Invalid(reason.to_string());
        let answer = crate::xml::decode(answer).map_err(|error| invalid(&error))?;
        let answer = String::from_utf8(answer).map_err(|error| invalid(&error))?;
        let own = self.own(host)?;
        let known = self.provider(false).await?;
        let check = |provider: &IdentityProvider| {
            answer::check(
                &answer,
                &Expected {
                    provider,
                    entity: &own.entity,
                    address: &own.answers_to,
                    requests,
                    now: self.now(),
                },
            )
        };
        let refused = match check(&known) {
            Ok(checked) => return Ok(checked),
            Err(refused) => refused,
        };
        // Only for a browser that has begun a login, and only when the keys of
        // the provider may have changed.
        if !requests.is_empty() && self.0.settings.metadata.is_some() {
            let fresh = self.provider(true).await?;
            if fresh != known {
                return check(&fresh).map_err(|error| invalid(&error));
            }
        }
        Err(invalid(&refused))
    }
}

/// Whether the settings name a provider.
fn has_provider(settings: &SamlSettings) -> bool {
    settings.metadata.is_some() || settings.login_url.is_some() || settings.issuer.is_some()
}

/// The provider without metadata.
fn by_hand(settings: &SamlSettings) -> Result<IdentityProvider, SamlError> {
    let missing = || {
        SamlError::Settings(
            "set `saml.metadata`, or all of `saml.issuer`, `saml.login_url` and `saml.certificates`"
                .to_owned(),
        )
    };
    let mut keys = Vec::new();
    for path in &settings.certificates {
        let wrong = |error: &dyn std::fmt::Display| {
            SamlError::Settings(format!(
                "saml.certificates: `{path}` cannot be used: {error}"
            ))
        };
        let content = std::fs::read(path).map_err(|error| wrong(&error))?;
        for certificate in Pem::iter_from_buffer(&content) {
            let certificate = certificate.map_err(|error| wrong(&error))?;
            keys.push(Key::of_certificate(&certificate.contents).map_err(|error| wrong(&error))?);
        }
    }
    if keys.is_empty() {
        return Err(missing());
    }
    Ok(IdentityProvider {
        issuer: settings.issuer.clone().ok_or_else(missing)?,
        login: settings.login_url.clone().ok_or_else(missing)?,
        keys,
    })
}

/// Makes the [`Saml`] of the configuration.
#[provides(default)]
pub fn saml(
    settings: Settings<SamlSettings>,
    clock: Clock,
    extension: Extension,
) -> Result<Saml, SamlError> {
    let missing = |text: &str| Err(SamlError::Settings(text.to_owned()));
    if extension.is_production() {
        if !has_provider(&settings) {
            return missing("set `saml.metadata`");
        }
        let is_safe = |address: &Option<String>| {
            address
                .as_ref()
                .is_some_and(|address| address.starts_with("https://"))
        };
        if !is_safe(&settings.address) {
            return missing(
                "set `saml.address` to the address of this application, such as https://shop.example.com",
            );
        }
        let metadata = settings.metadata.as_ref();
        if metadata.is_some_and(|place| place.contains("://") && !place.starts_with("https://")) {
            return missing("saml.metadata: use https in production");
        }
    }
    if has_provider(&settings) && settings.metadata.is_none() {
        by_hand(&settings)?;
    }
    let config = extension
        .config()
        .map_err(|error| SamlError::Settings(error.to_string()))?;
    let session = &config.security.session;
    if !session.enabled {
        return missing("set `security.session.enabled: true`, because the login is kept there");
    }
    let http = reqwest::Client::builder()
        .timeout(Duration::from_millis(settings.timeout_ms))
        .build()
        .map_err(provider)?;
    let saml = Saml(Arc::new(State {
        settings: (*settings).clone(),
        http,
        clock,
        extension: extension.clone(),
        started: OnceCell::new(),
        known: Mutex::default(),
    }));
    if !has_provider(&settings) && !extension.is_test() {
        // Before the first login, which would have to wait for it.
        let early = saml.clone();
        extension.when_ready("keycloak", async move {
            tokio::spawn(async move {
                if let Err(error) = early.provider(false).await {
                    tracing::warn!(%error, "logins do not work yet");
                }
            });
            Ok(())
        });
    }
    Ok(saml)
}
