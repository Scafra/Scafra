use reqwest::Method;
use scafra::{extension::Extension, prelude::*};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::{
    addresses::Rules, call::Target, client::Around, Call, Client, ClientError, ClientSettings,
};

/// The section `outbound` of the configuration, for [`PublicWeb`].
#[derive(Debug, Clone, Serialize, Deserialize, Config)]
#[config(prefix = "outbound")]
#[serde(default)]
pub struct OutboundSettings {
    /// How long an answer may take.
    pub timeout_ms: u64,
    /// `hooks.example.com` or `*.example.com`. Every public address when it is
    /// empty.
    pub allowed_hosts: Vec<String>,
    /// How large an answer may be.
    pub max_answer_bytes: usize,
}

impl Default for OutboundSettings {
    fn default() -> Self {
        Self {
            timeout_ms: 10_000,
            allowed_hosts: Vec::new(),
            max_answer_bytes: crate::settings::LARGEST_ANSWER,
        }
    }
}

/// Calls addresses that somebody else wrote, such as a webhook or a picture.
///
/// ```ignore
/// web.request(Method::POST, &customer.webhook)?.json(&event)?.send().await?;
/// ```
///
/// A server inside the network is never reached, whether it is written as a
/// name, as a number or as a redirect: the check is made on the address that
/// the connection goes to. The login of other clients is not sent.
#[derive(Debug, Clone)]
pub struct PublicWeb(Client);

impl PublicWeb {
    /// Without an application.
    pub fn new(settings: &OutboundSettings) -> Result<Self, ClientError> {
        Self::with(settings, &Around::default())
    }

    pub(crate) fn for_application(
        settings: &OutboundSettings,
        extension: &Extension,
    ) -> Result<Self, ClientError> {
        Self::with(settings, &Around::of(extension))
    }

    fn with(settings: &OutboundSettings, around: &Around) -> Result<Self, ClientError> {
        let hosts = &settings.allowed_hosts;
        let rules = Rules {
            public_only: true,
            hosts: (!hosts.is_empty()).then(|| hosts.clone()),
        };
        let settings = ClientSettings {
            timeout_ms: settings.timeout_ms,
            max_answer_bytes: settings.max_answer_bytes,
            // The addresses have nothing to do with each other.
            circuit_failures: 0,
            retries: 0,
            ..ClientSettings::default()
        };
        Client::build("public_web", &settings, None, rules, around).map(Self)
    }

    /// `address` is a whole one, such as `https://example.com/hook`.
    pub fn request(&self, method: Method, address: &str) -> Result<Call, ClientError> {
        let url = Url::parse(address).map_err(|_| ClientError::Address(self.0.name()))?;
        Ok(Call::new(self.0.clone(), method, Target::Url(url)))
    }

    /// Begins a `GET` request to an address that anybody may have chosen.
    pub fn get(&self, address: &str) -> Result<Call, ClientError> {
        self.request(Method::GET, address)
    }
}
