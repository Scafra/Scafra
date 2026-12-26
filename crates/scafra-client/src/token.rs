//! Tokens from an OAuth 2 server, with the client credentials flow.

use std::time::Duration;

use scafra::prelude::*;
use serde::Deserialize;
use tokio::{sync::Mutex, time::Instant};

use crate::{ClientError, OAuthSettings};

/// A token that is used until just before it ends.
#[derive(Debug)]
pub(crate) struct Tokens {
    settings: OAuthSettings,
    current: Mutex<Option<(Secret, Instant)>>,
}

#[derive(Deserialize)]
struct Issued {
    access_token: Secret,
    #[serde(default = "five_minutes")]
    expires_in: u64,
}

const fn five_minutes() -> u64 {
    300
}

impl Tokens {
    pub(crate) fn new(settings: OAuthSettings) -> Self {
        Self {
            settings,
            current: Mutex::new(None),
        }
    }

    /// Calls that need a token at the same time wait for one request.
    pub(crate) async fn token(
        &self,
        client: &'static str,
        http: &reqwest::Client,
    ) -> Result<Secret, ClientError> {
        let mut current = self.current.lock().await;
        if let Some((token, until)) = &*current {
            if Instant::now() < *until {
                return Ok(token.clone());
            }
        }
        let failed = |source: reqwest::Error| ClientError::Network {
            client,
            source: source.without_url().into(),
        };
        let mut form = vec![("grant_type", "client_credentials")];
        if let Some(scope) = &self.settings.scope {
            form.push(("scope", scope));
        }
        let form = serde_urlencoded::to_string(form).map_err(|error| ClientError::Argument {
            client,
            reason: error.to_string(),
        })?;
        let answer = http
            .post(&self.settings.token_url)
            .basic_auth(
                &self.settings.client_id,
                Some(self.settings.client_secret.expose()),
            )
            .header("content-type", "application/x-www-form-urlencoded")
            .body(form)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(failed)?;
        let issued = answer.json::<Issued>().await.map_err(failed)?;
        // A token that ends on its way would be refused.
        let lasts = Duration::from_secs(issued.expires_in.saturating_sub(30));
        *current = Some((issued.access_token.clone(), Instant::now() + lasts));
        Ok(issued.access_token)
    }

    /// The service did not accept the token, so the next call gets a new one.
    pub(crate) async fn forget(&self) {
        *self.current.lock().await = None;
    }
}
