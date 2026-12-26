//! Keycloak in a container, for development and tests.

use std::{hash::BuildHasher, time::Duration};

use scafra::extension::{Container, Extension};
use serde_json::{json, Value};

use crate::{SamlError, SamlSettings};

/// The password of everybody in `saml.dev_users`.
pub const DEV_PASSWORD: &str = "password";

const PATIENCE: usize = 180;

fn failed(error: impl std::fmt::Display) -> SamlError {
    SamlError::Provider(format!("Keycloak for development: {error}"))
}

/// Starts Keycloak, and makes the client and the users in the settings. Answers
/// with the address of the metadata.
pub(crate) async fn start(
    settings: &SamlSettings,
    extension: &Extension,
) -> Result<String, SamlError> {
    let service = extension
        .dev_service(|| {
            Container::new("keycloak", "keycloak/keycloak:26.4", 8080)
                .environment("KC_BOOTSTRAP_ADMIN_USERNAME", "admin")
                .environment("KC_BOOTSTRAP_ADMIN_PASSWORD", "admin")
                .arguments(["start-dev"])
        })
        .await
        .map_err(failed)?
        .ok_or_else(|| SamlError::Settings("set `saml.metadata`".to_owned()))?;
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

    let name = realm_name(settings, extension);
    let realm = realm(settings, &entity(settings, extension), &name).to_string();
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
    let address = format!("{base}/realms/{name}/protocol/saml/descriptor");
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

/// What the application is called there. Its address can change at each start.
pub(crate) fn entity(settings: &SamlSettings, extension: &Extension) -> String {
    let entity = settings.entity_id.clone();
    entity.unwrap_or_else(|| extension.application().to_owned())
}

/// Other settings make another realm, so a change is seen at the next start.
fn realm_name(settings: &SamlSettings, extension: &Extension) -> String {
    let settings = realm(settings, &entity(settings, extension), "").to_string();
    let hasher = std::hash::BuildHasherDefault::<std::hash::DefaultHasher>::default();
    let hash = hasher.hash_one(settings);
    format!("{}-{:08x}", extension.application(), hash >> 32)
}

fn realm(settings: &SamlSettings, entity: &str, name: &str) -> Value {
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
    json!({
        "realm": name, "enabled": true, "sslRequired": "none",
        "roles": { "realm": roles },
        "users": users,
        "clients": [{
            "clientId": entity,
            "enabled": true, "protocol": "saml", "fullScopeAllowed": true,
            // Only for this computer, where the port can be any.
            "redirectUris": ["*"],
            "attributes": {
                "saml.assertion.signature": "true",
                "saml.server.signature": "false",
                "saml.client.signature": "false",
                "saml.authnstatement": "true",
                "saml.encrypt": "false",
                "saml.force.post.binding": "true",
                "saml_name_id_format": "username",
                "saml_force_name_id_format": "true",
                "saml_signature_canonicalization_method":
                    "http://www.w3.org/2001/10/xml-exc-c14n#",
            },
            "protocolMappers": [{
                "name": "roles", "protocol": "saml",
                "protocolMapper": "saml-role-list-mapper",
                "config": {
                    "attribute.name": settings.roles_attribute, "single": "true",
                    "attribute.nameformat": "Basic",
                },
            }],
        }],
    })
}
