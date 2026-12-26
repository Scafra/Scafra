//! What is asked of the provider.

use std::{sync::Arc, time::Duration};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use openidconnect::{
    core::{CoreAuthenticationFlow, CoreClient, CoreIdToken},
    reqwest, AuthorizationCode, ClientId, ClientSecret, CsrfToken, IssuerUrl, LogoutRequest, Nonce,
    OAuth2TokenResponse, PkceCodeChallenge, PkceCodeVerifier, PostLogoutRedirectUrl,
    ProviderMetadataWithLogout, RedirectUrl, Scope, TokenResponse,
};
use scafra::{extension::Extension, prelude::*};
use serde::{Deserialize, Serialize};
use tokio::{
    sync::{Mutex, OnceCell},
    time::Instant,
};

use crate::{Claims, OidcSettings};

/// Keys and addresses of the provider are read again after this time.
const FRESH: Duration = Duration::from_secs(3600);

/// The provider, with its addresses and keys.
#[derive(Clone)]
pub struct Oidc(Arc<State>);

struct State {
    settings: OidcSettings,
    http: reqwest::Client,
    extension: Extension,
    /// Of the Keycloak for development.
    started: OnceCell<String>,
    metadata: Mutex<Option<(Instant, Arc<ProviderMetadataWithLogout>)>>,
}

impl std::fmt::Debug for Oidc {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Oidc")
            .field("issuer", &self.0.settings.issuer)
            .finish_non_exhaustive()
    }
}

/// Why a login at the provider failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum OidcError {
    /// The section `oidc` of the configuration is not valid.
    #[error("{0}")]
    Settings(String),
    /// The provider did not answer, or not as the standard says.
    #[error("the provider could not be used: {0}")]
    Provider(String),
    /// The browser came back with something that does not belong to its login.
    #[error("the login is not valid: {0}")]
    Invalid(String),
}

impl From<OidcError> for AppError {
    fn from(error: OidcError) -> Self {
        match error {
            OidcError::Invalid(reason) => {
                tracing::warn!(%reason, "a login was refused");
                Self::Problem(
                    Problem::new(400, "login_not_valid")
                        .detail("The login could not be completed. Please try again."),
                )
            }
            OidcError::Provider(reason) => {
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

/// What the browser must bring back.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Pending {
    pub(crate) state: String,
    nonce: String,
    verifier: String,
    /// Where the user wanted to go.
    pub(crate) next: String,
}

fn text(error: impl std::error::Error) -> String {
    let mut text = error.to_string();
    let mut cause = error.source();
    while let Some(error) = cause {
        text = format!("{text}: {error}");
        cause = error.source();
    }
    text
}

impl Oidc {
    async fn issuer(&self) -> Result<String, OidcError> {
        let State {
            settings,
            extension,
            started,
            ..
        } = &*self.0;
        if !settings.issuer.is_empty() {
            return Ok(settings.issuer.clone());
        }
        let start = || crate::dev::start(settings, extension);
        started.get_or_try_init(start).await.cloned()
    }

    async fn metadata(&self, again: bool) -> Result<Arc<ProviderMetadataWithLogout>, OidcError> {
        let mut kept = self.0.metadata.lock().await;
        if let Some((read, metadata)) = &*kept {
            // Somebody with wrong tokens cannot make us ask all the time.
            let limit = if again {
                Duration::from_secs(30)
            } else {
                FRESH
            };
            if read.elapsed() < limit {
                return Ok(Arc::clone(metadata));
            }
        }
        let issuer = IssuerUrl::new(self.issuer().await?)
            .map_err(|error| OidcError::Settings(format!("oidc.issuer: {error}")))?;
        let metadata = ProviderMetadataWithLogout::discover_async(issuer, &self.0.http)
            .await
            .map_err(|error| OidcError::Provider(text(error)))?;
        let metadata = Arc::new(metadata);
        *kept = Some((Instant::now(), Arc::clone(&metadata)));
        Ok(metadata)
    }

    /// `host` is used when `oidc.address` is not set, as in development.
    fn address(&self, host: Option<&str>, path: &str) -> Result<String, OidcError> {
        let base = match (&self.0.settings.address, host) {
            (Some(address), _) => address.trim_end_matches('/').to_owned(),
            (None, Some(host)) => format!("http://{host}"),
            (None, None) => return Err(OidcError::Settings("set `oidc.address`".to_owned())),
        };
        Ok(format!("{base}{path}"))
    }

    fn redirect(&self, host: Option<&str>) -> Result<RedirectUrl, OidcError> {
        RedirectUrl::new(self.address(host, "/login/oidc/callback")?)
            .map_err(|error| OidcError::Settings(format!("oidc.address: {error}")))
    }

    fn client_id(&self) -> ClientId {
        ClientId::new(self.0.settings.client_id.clone())
    }

    fn secret(&self) -> Option<ClientSecret> {
        let secret = self.0.settings.client_secret.as_ref();
        secret.map(|secret| ClientSecret::new(secret.expose().clone()))
    }

    /// Where to send the browser, and what it must bring back.
    pub(crate) async fn begin(
        &self,
        host: Option<&str>,
        next: String,
    ) -> Result<(String, Pending), OidcError> {
        let metadata = self.metadata(false).await?;
        let client = CoreClient::from_provider_metadata(
            (*metadata).clone(),
            self.client_id(),
            self.secret(),
        )
        .set_redirect_uri(self.redirect(host)?);
        let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
        let scopes = self.0.settings.scopes.iter().cloned().map(Scope::new);
        let (address, state, nonce) = client
            .authorize_url(
                CoreAuthenticationFlow::AuthorizationCode,
                CsrfToken::new_random,
                Nonce::new_random,
            )
            .add_scopes(scopes)
            .set_pkce_challenge(challenge)
            .url();
        let pending = Pending {
            state: state.secret().clone(),
            nonce: nonce.secret().clone(),
            verifier: verifier.secret().clone(),
            next,
        };
        Ok((address.to_string(), pending))
    }

    /// Exchanges the code. Answers with the checked claims and the token, which
    /// the logout needs.
    pub(crate) async fn complete(
        &self,
        host: Option<&str>,
        code: String,
        pending: &Pending,
    ) -> Result<(Claims, String), OidcError> {
        let metadata = self.metadata(false).await?;
        let client = CoreClient::from_provider_metadata(
            (*metadata).clone(),
            self.client_id(),
            self.secret(),
        )
        .set_redirect_uri(self.redirect(host)?);
        let answer = client
            .exchange_code(AuthorizationCode::new(code))
            .map_err(|error| OidcError::Provider(text(error)))?
            .set_pkce_verifier(PkceCodeVerifier::new(pending.verifier.clone()))
            .request_async(&self.0.http)
            .await
            .map_err(|error| match error {
                // A code that is wrong, old or used is the fault of the browser.
                openidconnect::RequestTokenError::ServerResponse(answer) => {
                    OidcError::Invalid(answer.to_string())
                }
                error => OidcError::Provider(text(error)),
            })?;
        let token = answer
            .id_token()
            .ok_or_else(|| OidcError::Provider("the answer has no ID token".to_owned()))?;
        if !self.is_valid(&metadata, token, pending) {
            // The keys of the provider may have changed.
            let metadata = self.metadata(true).await?;
            if !self.is_valid(&metadata, token, pending) {
                return Err(OidcError::Invalid("the ID token is not valid".to_owned()));
            }
        }
        // The library checked the token, and only knows the standard claims.
        let token = token.to_string();
        let claims = token
            .split('.')
            .nth(1)
            .and_then(|payload| URL_SAFE_NO_PAD.decode(payload).ok())
            .and_then(|payload| serde_json::from_slice(&payload).ok())
            .ok_or_else(|| OidcError::Provider("the ID token cannot be read".to_owned()))?;
        // The access token is for calls to others, which is not done here.
        let _ = answer.access_token();
        Ok((Claims(claims), token))
    }

    /// The signature, the issuer, the audience, the time and the nonce.
    fn is_valid(
        &self,
        metadata: &ProviderMetadataWithLogout,
        token: &CoreIdToken,
        pending: &Pending,
    ) -> bool {
        let client =
            CoreClient::from_provider_metadata(metadata.clone(), self.client_id(), self.secret());
        let claims = token.claims(
            &client.id_token_verifier(),
            &Nonce::new(pending.nonce.clone()),
        );
        if let Err(error) = &claims {
            tracing::warn!(reason = %text(error), "an ID token was refused");
        }
        claims.is_ok()
    }

    /// Where the browser ends its session at the provider, when it can.
    pub(crate) async fn end(&self, host: Option<&str>, token: Option<String>) -> Option<String> {
        let metadata = self.metadata(false).await.ok()?;
        let end = metadata
            .additional_metadata()
            .end_session_endpoint
            .clone()?;
        let after = self.address(host, &self.0.settings.after_logout).ok()?;
        let mut request = LogoutRequest::from(end)
            .set_client_id(self.client_id())
            .set_post_logout_redirect_uri(PostLogoutRedirectUrl::new(after).ok()?);
        let token = token.and_then(|token| token.parse::<CoreIdToken>().ok());
        if let Some(token) = &token {
            request = request.set_id_token_hint(token);
        }
        Some(request.http_get_url().to_string())
    }

    pub(crate) fn settings(&self) -> &OidcSettings {
        &self.0.settings
    }
}

/// Makes the [`Oidc`] of the configuration.
#[provides(default)]
pub fn oidc(settings: Settings<OidcSettings>, extension: Extension) -> Result<Oidc, OidcError> {
    let missing = |text: &str| Err(OidcError::Settings(text.to_owned()));
    if settings.client_id.is_empty() {
        return missing("set `oidc.client_id`");
    }
    if extension.is_production() {
        if settings.issuer.is_empty() {
            return missing("set `oidc.issuer`");
        }
        if settings.address.is_none() {
            return missing("set `oidc.address`, such as https://shop.example.com");
        }
        if !settings.issuer.starts_with("https://") {
            return missing("oidc.issuer: use https in production");
        }
    }
    let config = extension
        .config()
        .map_err(|error| OidcError::Settings(error.to_string()))?;
    let session = &config.security.session;
    if !session.enabled {
        return missing("set `security.session.enabled: true`, because the login is kept there");
    }
    if session.same_site == scafra::security::SameSite::Strict {
        return missing("set `security.session.same_site: lax`; otherwise the browser comes back from the provider without its session");
    }
    let timeout = Duration::from_millis(settings.timeout_ms);
    let http = reqwest::Client::builder()
        // The provider cannot send our secret somewhere else.
        .redirect(reqwest::redirect::Policy::none())
        .timeout(timeout)
        .build()
        .map_err(|error| OidcError::Provider(text(error)))?;
    let oidc = Oidc(Arc::new(State {
        settings: (*settings).clone(),
        http,
        extension: extension.clone(),
        started: OnceCell::new(),
        metadata: Mutex::default(),
    }));
    if settings.issuer.is_empty() && !extension.is_test() {
        // Before the first login, which would have to wait for it.
        let early = oidc.clone();
        extension.when_ready("keycloak", async move {
            tokio::spawn(async move {
                if let Err(error) = early.issuer().await {
                    tracing::warn!(%error, "logins do not work yet");
                }
            });
            Ok(())
        });
    }
    Ok(oidc)
}
