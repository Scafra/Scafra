//! Login with an account from somewhere else: Keycloak, Entra ID, Auth0, Google
//! and every other provider of OpenID Connect.
//!
//! ```yaml
//! security:
//!   enabled: true
//!   session:
//!     enabled: true
//!     login_path: /login/oidc
//! oidc:
//!   issuer: https://login.example.com/realms/shop
//!   client_id: shop
//!   # client_secret: SCAFRA_OIDC_CLIENT_SECRET
//!   address: https://shop.example.com
//!   roles_claim: roles
//! ```
//!
//! The application gets three routes:
//!
//! | Route | |
//! |---|---|
//! | `GET /login/oidc?next=/orders` | sends the browser to the provider |
//! | `GET /login/oidc/callback` | where it comes back; register this address at the provider |
//! | `POST /logout/oidc` | ends the session here and at the provider |
//!
//! Without `oidc.issuer`, Keycloak is started in a container for development and
//! tests, with the users in `oidc.dev_users`. The password is `password`.
//!
//! It is the authorization code flow with PKCE, a state and a nonce. The user
//! is kept in a session of `scafra-session`.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod dev;
pub mod provider;
pub mod routes;

pub use dev::DEV_PASSWORD;
pub use provider::{Oidc, OidcError};

use std::collections::BTreeMap;

use scafra::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The section `oidc` of the configuration.
#[derive(Debug, Clone, Serialize, Deserialize, Config)]
#[config(prefix = "oidc")]
#[serde(default, deny_unknown_fields)]
pub struct OidcSettings {
    /// The provider. Without one, Keycloak is started for development. It has a
    /// document at `/.well-known/openid-configuration`.
    pub issuer: String,
    /// What the provider calls this application.
    pub client_id: String,
    /// None for a client without a secret. PKCE is used either way.
    pub client_secret: Option<Secret>,
    /// The address of this application, as browsers see it, such as
    /// `https://shop.example.com`. Production needs it.
    pub address: Option<String>,
    /// Asked for besides `openid`.
    pub scopes: Vec<String>,
    /// What the user is called here. `sub` never changes.
    pub name_claim: String,
    /// A list of roles, such as `roles`, or `realm_access.roles` inside another
    /// claim.
    pub roles_claim: String,
    /// Where a user goes after the login.
    pub after_login: String,
    /// Where a user goes after the logout.
    pub after_logout: String,
    /// How long to wait for the provider.
    pub timeout_ms: u64,
    /// Users and their roles in the Keycloak that is started for development
    /// and tests, when `issuer` is not set. The password is `password`.
    pub dev_users: BTreeMap<String, Vec<String>>,
}

impl Default for OidcSettings {
    fn default() -> Self {
        Self {
            issuer: String::new(),
            client_id: String::new(),
            client_secret: None,
            address: None,
            scopes: vec!["profile".to_owned(), "email".to_owned()],
            name_claim: "sub".to_owned(),
            roles_claim: "roles".to_owned(),
            after_login: "/".to_owned(),
            after_logout: "/".to_owned(),
            timeout_ms: 10_000,
            dev_users: BTreeMap::from([
                ("admin".to_owned(), vec!["admin".to_owned()]),
                ("user".to_owned(), Vec::new()),
            ]),
        }
    }
}

/// What the provider says about a user, after the signature has been checked.
#[derive(Debug, Clone)]
pub struct Claims(pub Value);

impl Claims {
    /// `email`, or `realm_access.roles` for a claim inside another one.
    pub fn get(&self, path: &str) -> Option<&Value> {
        // Some providers use addresses with dots as names.
        self.0.get(path).or_else(|| {
            path.split('.')
                .try_fold(&self.0, |value, name| value.get(name))
        })
    }

    /// A text at this path, such as `address.country`.
    pub fn text(&self, path: &str) -> Option<&str> {
        self.get(path)?.as_str()
    }

    /// The texts in a list.
    pub fn list(&self, path: &str) -> Vec<String> {
        let values = self.get(path).and_then(Value::as_array);
        values
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect()
    }
}

/// Turns what the provider says into a user of the application.
///
/// Provide `Arc<dyn OidcUsers>` to look the user up, or to refuse one with
/// `None`. Otherwise `oidc.name_claim` and `oidc.roles_claim` are used as they
/// are.
#[async_trait::async_trait]
pub trait OidcUsers: Send + Sync {
    /// The user of this application for what the provider says. `None` refuses
    /// the login.
    async fn recognise(
        &self,
        claims: &Claims,
    ) -> Result<Option<CurrentUser>, Box<dyn std::error::Error + Send + Sync>>;
}

struct FromClaims {
    name: String,
    roles: String,
}

#[async_trait::async_trait]
impl OidcUsers for FromClaims {
    async fn recognise(
        &self,
        claims: &Claims,
    ) -> Result<Option<CurrentUser>, Box<dyn std::error::Error + Send + Sync>> {
        let name = claims
            .text(&self.name)
            .ok_or_else(|| format!("the provider sent no claim `{}`", self.name))?;
        Ok(Some(
            CurrentUser::new(name).with_roles(claims.list(&self.roles)),
        ))
    }
}

/// Used unless the application provides its own [`OidcUsers`].
#[provides(default)]
pub fn users_from_claims(settings: Settings<OidcSettings>) -> Arc<dyn OidcUsers> {
    Arc::new(FromClaims {
        name: settings.name_claim.clone(),
        roles: settings.roles_claim.clone(),
    })
}

scafra::module!();

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claims_can_be_inside_others() {
        let claims = Claims(serde_json::json!({
            "email": "ada@example.com",
            "realm_access": { "roles": ["clerk", 7] },
            "https://shop.example/roles": ["admin"],
        }));
        assert_eq!(claims.text("email"), Some("ada@example.com"));
        assert_eq!(claims.list("realm_access.roles"), ["clerk"]);
        assert_eq!(claims.list("https://shop.example/roles"), ["admin"]);
        assert!(claims.list("roles").is_empty());
    }
}
