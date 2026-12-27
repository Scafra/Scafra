//! Login with SAML 2.0: Microsoft Entra ID, AD FS, Okta, Shibboleth, Keycloak
//! and the other identity providers of companies and universities.
//!
//! ```yaml
//! security:
//!   enabled: true
//!   session:
//!     enabled: true
//!     login_path: /login/saml
//! saml:
//!   address: https://shop.example.com
//!   metadata: https://login.example.com/federationmetadata.xml
//!   name_attribute: email
//!   roles_attribute: groups
//!   roles:
//!     clerk: [shop-staff]
//! ```
//!
//! That is all. Give the provider the address
//! `https://shop.example.com/login/saml/metadata`, which has what it needs to
//! know. Without `saml.metadata`, Keycloak is started in a container for
//! development and tests, with the users in `saml.dev_users`.
//!
//! OpenID Connect is newer and simpler. Use `scafra-security-oidc` when the
//! provider has both.
//!
//! # What is checked
//!
//! - The signature on the assertion, or on the whole answer, with a key from the
//!   metadata or the configuration. A key in the answer itself counts for
//!   nothing. RSA and ECDSA with SHA-256 or longer are accepted, and SHA-1 is
//!   not.
//! - Everything is read from the bytes that were signed, so an answer cannot
//!   have a signed part and another part that is used.
//! - The provider, the application, the address and the times.
//! - The assertion answers a login that the same browser has begun, and each
//!   login can be completed once. A stolen answer is of no use, and nobody can
//!   be signed in as somebody else.
//! - Documents with a DTD, comments or instructions are refused.
//!
//! # What there is not
//!
//! Encrypted assertions, signed requests, logins that begin at the provider, and
//! single logout. TLS protects the assertion on its way, and
//! [`Session::logout`](scafra_session::Session::logout) ends the login here.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod answer;
mod dev;
mod metadata;
pub mod provider;
pub mod routes;
mod xml;

pub use dev::DEV_PASSWORD;
pub use provider::{Saml, SamlError};

use std::collections::BTreeMap;

use scafra::prelude::*;
use serde::{Deserialize, Serialize};

/// The section `saml` of the configuration.
#[derive(Debug, Clone, Serialize, Deserialize, Config)]
#[config(prefix = "saml")]
#[serde(default, deny_unknown_fields)]
pub struct SamlSettings {
    /// The address of this application, as browsers see it, such as
    /// `https://shop.example.com`. Production needs it.
    pub address: Option<String>,
    /// What this application is called at the provider. Otherwise it is
    /// `{address}/login/saml/metadata`.
    pub entity_id: Option<String>,
    /// A file, or an address with `https://`. It is read again when the provider
    /// has a new key.
    pub metadata: Option<String>,
    /// What the provider is called. It is needed without metadata, or when the
    /// metadata has several providers.
    pub issuer: Option<String>,
    /// Where the browser is sent, when there is no metadata.
    pub login_url: Option<String>,
    /// Files with the certificates of the provider, when there is no metadata.
    pub certificates: Vec<String>,
    /// The attribute with the name of the user. Otherwise it is the `NameID`.
    pub name_attribute: Option<String>,
    /// The attribute with the roles or groups.
    pub roles_attribute: String,
    /// The values that give each role. When there are none, the values are the
    /// roles.
    pub roles: BTreeMap<String, Vec<String>>,
    /// Where a user goes after the login.
    pub after_login: String,
    /// How long to wait for the metadata.
    pub timeout_ms: u64,
    /// Users and their roles in the Keycloak that is started for development
    /// and tests, when no provider is set. The password is `password`.
    pub dev_users: BTreeMap<String, Vec<String>>,
}

impl Default for SamlSettings {
    fn default() -> Self {
        Self {
            address: None,
            entity_id: None,
            metadata: None,
            issuer: None,
            login_url: None,
            certificates: Vec::new(),
            name_attribute: None,
            roles_attribute: "Role".to_owned(),
            roles: BTreeMap::new(),
            after_login: "/".to_owned(),
            timeout_ms: 10_000,
            dev_users: BTreeMap::from([
                ("admin".to_owned(), vec!["admin".to_owned()]),
                ("user".to_owned(), Vec::new()),
            ]),
        }
    }
}

/// What the provider says about a user, after everything has been checked.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Assertion {
    /// The name that the provider has for the user.
    pub name_id: Option<String>,
    /// Which kind of name that is.
    pub name_id_format: Option<String>,
    /// The attributes, by their names.
    pub attributes: BTreeMap<String, Vec<String>>,
}

impl Assertion {
    /// The first value of an attribute.
    pub fn attribute(&self, name: &str) -> Option<&str> {
        self.list(name).first().map(String::as_str)
    }

    /// All values of an attribute.
    pub fn list(&self, name: &str) -> &[String] {
        self.attributes.get(name).map_or(&[], Vec::as_slice)
    }
}

/// Turns what the provider says into a user of the application.
///
/// Provide `Arc<dyn SamlUsers>` to look the user up, or to refuse one with
/// `None`. Otherwise the settings `saml.name_attribute`, `saml.roles_attribute`
/// and `saml.roles` decide.
#[async_trait::async_trait]
pub trait SamlUsers: Send + Sync {
    /// The user of this application. `None` refuses the login.
    async fn recognise(
        &self,
        assertion: &Assertion,
    ) -> Result<Option<CurrentUser>, Box<dyn std::error::Error + Send + Sync>>;
}

struct FromAssertion(SamlSettings);

/// A new name at each login.
const TRANSIENT: &str = "urn:oasis:names:tc:SAML:2.0:nameid-format:transient";

#[async_trait::async_trait]
impl SamlUsers for FromAssertion {
    async fn recognise(
        &self,
        assertion: &Assertion,
    ) -> Result<Option<CurrentUser>, Box<dyn std::error::Error + Send + Sync>> {
        let settings = &self.0;
        let name = match &settings.name_attribute {
            Some(attribute) => assertion.attribute(attribute).ok_or_else(|| {
                let known = assertion.attributes.keys().cloned().collect::<Vec<_>>();
                format!("the provider sent no attribute `{attribute}`, but {known:?}")
            })?,
            None if assertion.name_id_format.as_deref() == Some(TRANSIENT) => {
                return Err(
                    "the provider names the user differently each time; set `saml.name_attribute`"
                        .into(),
                );
            }
            None => assertion
                .name_id
                .as_deref()
                .ok_or("the provider sent no name; set `saml.name_attribute`")?,
        };
        let values = assertion.list(&settings.roles_attribute);
        let roles = if settings.roles.is_empty() {
            values.to_vec()
        } else {
            let given = settings.roles.iter();
            let given =
                given.filter(|(_, groups)| groups.iter().any(|group| values.contains(group)));
            given.map(|(role, _)| role.clone()).collect()
        };
        Ok(Some(CurrentUser::new(name).with_roles(roles)))
    }
}

/// Used unless the application provides its own [`SamlUsers`].
#[provides(default)]
pub fn users_from_assertions(settings: Settings<SamlSettings>) -> Arc<dyn SamlUsers> {
    Arc::new(FromAssertion((*settings).clone()))
}

scafra::module!();

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn groups_give_the_roles_in_the_settings() {
        let mut settings = SamlSettings {
            roles_attribute: "groups".to_owned(),
            ..SamlSettings::default()
        };
        let mut assertion = Assertion {
            name_id: Some("ada".to_owned()),
            ..Assertion::default()
        };
        let groups = vec!["staff".to_owned(), "admin".to_owned()];
        assertion.attributes.insert("groups".to_owned(), groups);
        let user = |settings: &SamlSettings, assertion: &Assertion| {
            let users = FromAssertion(settings.clone());
            let assertion = assertion.clone();
            async move {
                users
                    .recognise(&assertion)
                    .await
                    .map(|user| user.expect("a user"))
            }
        };
        let ada = user(&settings, &assertion).await.expect("ada");
        assert!(ada.has_role("staff") && ada.has_role("admin"));
        settings
            .roles
            .insert("clerk".to_owned(), vec!["staff".to_owned()]);
        let ada = user(&settings, &assertion).await.expect("ada");
        assert!(ada.has_role("clerk") && !ada.has_role("admin") && !ada.has_role("staff"));

        assertion.name_id_format = Some(TRANSIENT.to_owned());
        assert!(user(&settings, &assertion).await.is_err());
        settings.name_attribute = Some("mail".to_owned());
        let error = user(&settings, &assertion).await.expect_err("no mail");
        assert!(error.to_string().contains("groups"), "{error}");
    }
}
