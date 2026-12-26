//! Keycloak in a container, for development and tests.

use std::{hash::BuildHasher, time::Duration};

use openidconnect::reqwest;
use scafra::extension::{Container, Extension};
use serde_json::{json, Value};

use crate::{OidcError, OidcSettings};

/// The password of everybody in `oidc.dev_users`.
pub const DEV_PASSWORD: &str = "password";

const PATIENCE: usize = 180;

fn failed(error: impl std::fmt::Display) -> OidcError {
    OidcError::Provider(format!("Keycloak for development: {error}"))
}

/// Starts Keycloak, and makes the client and the users in the settings. Answers
/// with the address of the issuer.
pub(crate) async fn start(
    settings: &OidcSettings,
    extension: &Extension,
) -> Result<String, OidcError> {
    let service = extension
        .dev_service(|| {
            Container::new("keycloak", "keycloak/keycloak:26.4", 8080)
                .environment("KC_BOOTSTRAP_ADMIN_USERNAME", "admin")
                .environment("KC_BOOTSTRAP_ADMIN_PASSWORD", "admin")
                .arguments(["start-dev"])
        })
        .await
        .map_err(failed)?
        .ok_or_else(|| OidcError::Settings("set `oidc.issuer`".to_owned()))?;
    let base = format!("http://127.0.0.1:{}", service.port());
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(failed)?;
    let mut left = PATIENCE;
    loop {
        let answer = http.get(format!("{base}/realms/master")).send().await;
        if answer.is_ok_and(|answer| answer.status().is_success()) {
            break;
        }
        left -= 1;
        if left == 0 {
            return Err(failed("it does not start"));
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let token = http
        .post(format!(
            "{base}/realms/master/protocol/openid-connect/token"
        ))
        .form(&[
            ("grant_type", "password"),
            ("client_id", "admin-cli"),
            ("username", "admin"),
            ("password", "admin"),
        ])
        .send()
        .await
        .map_err(failed)?
        .text()
        .await
        .map_err(failed)?;
    let token = serde_json::from_str::<Value>(&token).map_err(failed)?;
    let token = token["access_token"]
        .as_str()
        .ok_or_else(|| failed("it does not let us in"))?;

    let name = realm_name(settings, extension.application());
    let realm = realm(settings, &name).to_string();
    let made = http
        .post(format!("{base}/admin/realms"))
        .bearer_auth(token)
        .header("content-type", "application/json")
        .body(realm)
        .send()
        .await
        .map_err(failed)?
        .status()
        .as_u16();
    // It is there when an earlier start made it, or another test at the same
    // time.
    if !matches!(made, 201 | 409) {
        return Err(failed(format!("the realm was answered with {made}")));
    }
    let address = format!("{base}/realms/{name}");
    let mut left = PATIENCE;
    while !http
        .get(&address)
        .send()
        .await
        .is_ok_and(|answer| answer.status().is_success())
    {
        left -= 1;
        if left == 0 {
            return Err(failed("the realm does not become ready"));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    if !extension.is_test() {
        let users = settings.dev_users.keys().cloned().collect::<Vec<_>>();
        tracing::info!(
            admin = %format_args!("{base}/admin (admin, admin)"),
            users = %users.join(", "),
            password = DEV_PASSWORD,
            "Keycloak for development is ready"
        );
    }
    Ok(address)
}

/// Other settings make another realm, so a change is seen at the next start.
fn realm_name(settings: &OidcSettings, application: &str) -> String {
    let settings = realm(settings, "").to_string();
    let hasher = std::hash::BuildHasherDefault::<std::hash::DefaultHasher>::default();
    let hash = hasher.hash_one(settings);
    format!("{application}-{:08x}", hash >> 32)
}

fn realm(settings: &OidcSettings, name: &str) -> Value {
    let roles = settings
        .dev_users
        .values()
        .flatten()
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .map(|role| json!({ "name": role }))
        .collect::<Vec<_>>();
    let users = settings
        .dev_users
        .iter()
        .map(|(name, roles)| {
            json!({
                "username": name, "enabled": true, "email": format!("{name}@example.com"),
                "emailVerified": true, "firstName": name, "lastName": "Example",
                "realmRoles": roles,
                "credentials": [
                    { "type": "password", "value": DEV_PASSWORD, "temporary": false },
                ],
            })
        })
        .collect::<Vec<_>>();
    let secret = settings
        .client_secret
        .as_ref()
        .map(|secret| secret.expose());
    json!({
        "realm": name, "enabled": true, "sslRequired": "none",
        "roles": { "realm": roles },
        "users": users,
        "clients": [{
            "clientId": settings.client_id, "enabled": true,
            "secret": secret, "publicClient": secret.is_none(),
            // Only for this computer, where the port can be any.
            "redirectUris": ["*"],
            "attributes": {
                "pkce.code.challenge.method": "S256",
                "post.logout.redirect.uris": "+",
            },
            "protocolMappers": [{
                "name": "roles", "protocol": "openid-connect",
                "protocolMapper": "oidc-usermodel-realm-role-mapper",
                "config": {
                    "claim.name": settings.roles_claim, "multivalued": "true",
                    "jsonType.label": "String", "id.token.claim": "true",
                },
            }],
        }],
    })
}
