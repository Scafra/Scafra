use std::collections::BTreeMap;

use scafra::prelude::*;
use serde::{Deserialize, Serialize};

/// The section `clients` of the configuration, by the name of the client.
#[derive(Debug, Clone, Default, Serialize, Deserialize, Config)]
#[config(prefix = "clients")]
#[serde(transparent)]
pub struct ClientsSettings {
    /// Each client by its name.
    pub all: BTreeMap<String, ClientSettings>,
}

/// How one service is reached.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ClientSettings {
    /// Where the service is.
    pub url: Option<String>,
    /// How long one attempt may take.
    pub timeout_ms: u64,
    /// How long it may take to connect.
    pub connect_timeout_ms: u64,
    /// How often a call that changes nothing is tried again.
    pub retries: u32,
    /// How long to wait before the second attempt.
    pub retry_delay_ms: u64,
    /// After so many failures in a row, the service is left alone. 0 is never.
    pub circuit_failures: u32,
    /// How long it is left alone.
    pub circuit_open_ms: u64,
    /// How many calls can run at the same time. 0 is no limit.
    pub concurrency: usize,
    /// Sent as `Authorization: Bearer`.
    pub bearer: Option<Secret>,
    /// The user for a login with a password.
    pub username: Option<String>,
    /// The password of that user.
    pub password: Option<Secret>,
    /// Gets a token from a provider, and a new one before it ends.
    pub oauth: Option<OAuthSettings>,
    /// Sent with every call.
    pub headers: BTreeMap<String, Secret>,
    /// Sends the token of the caller of this application on.
    pub forward_token: bool,
    /// A certificate to trust, as PEM, beside those of the system.
    pub ca_file: Option<std::path::PathBuf>,
    /// The certificate and the key in one file.
    pub identity_file: Option<std::path::PathBuf>,
    /// How often the two files are looked at. A renewed certificate is used
    /// without a restart.
    pub certificate_reload_seconds: u64,
    /// Refuses addresses inside the network, also after a redirect.
    pub public_only: bool,
    /// `api.example.com` or `*.example.com`.
    pub allowed_hosts: Vec<String>,
    /// How large an answer may be.
    pub max_answer_bytes: usize,
    /// Secrets are not sent over `http://` in production without this.
    pub allow_http: bool,
}

/// The client credentials flow.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OAuthSettings {
    /// Where tokens come from.
    pub token_url: String,
    /// What the provider calls this application.
    pub client_id: String,
    /// The secret that the provider gave.
    pub client_secret: Secret,
    /// What to ask for.
    #[serde(default)]
    pub scope: Option<String>,
}

pub(crate) const LARGEST_ANSWER: usize = 10 * 1024 * 1024;

impl Default for ClientSettings {
    fn default() -> Self {
        Self {
            url: None,
            timeout_ms: 10_000,
            connect_timeout_ms: 2_000,
            retries: 2,
            retry_delay_ms: 100,
            circuit_failures: 5,
            circuit_open_ms: 30_000,
            concurrency: 100,
            bearer: None,
            username: None,
            password: None,
            oauth: None,
            headers: BTreeMap::new(),
            forward_token: false,
            ca_file: None,
            identity_file: None,
            certificate_reload_seconds: 60,
            public_only: false,
            allowed_hosts: Vec::new(),
            max_answer_bytes: LARGEST_ANSWER,
            allow_http: false,
        }
    }
}

impl ClientSettings {
    /// Whether a call shows who this application or its caller is.
    pub(crate) fn has_secrets(&self) -> bool {
        self.bearer.is_some()
            || self.password.is_some()
            || self.oauth.is_some()
            || self.forward_token
            || !self.headers.is_empty()
    }
}
