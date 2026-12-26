//! Bearer and Basic credential parsing and principal construction.

#[cfg(feature = "jwt")]
use crate::jwt;
use crate::{config::SecurityConfig, jwks::JwksCache};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use std::{collections::HashSet, sync::Arc};

#[derive(Clone, Default, PartialEq, Eq)]
pub(super) struct Principal {
    pub(super) roles: HashSet<String>,
    pub(super) scopes: HashSet<String>,
    pub(super) is_jwt: bool,
    pub(super) name: Option<String>,
    pub(super) tenant: Option<String>,
}

pub(super) async fn authenticate(
    config: &SecurityConfig,
    _jwks: &JwksCache,
    #[cfg(feature = "jwt")] tokens: &jwt::Tokens,
    authorization: Option<&str>,
) -> Option<Arc<Principal>> {
    let authorization = authorization?;
    let (scheme, credential) = authorization.split_once(' ')?;
    if credential.is_empty() || credential.bytes().any(|byte| byte.is_ascii_whitespace()) {
        return None;
    }

    if scheme.eq_ignore_ascii_case("bearer") {
        if config.jwt.enabled {
            #[cfg(feature = "jwt")]
            {
                return jwt::validate_jwt(&config.jwt, tokens, _jwks, credential).await;
            }
            #[cfg(not(feature = "jwt"))]
            {
                return None;
            }
        }
        if config
            .bearer_token
            .as_deref()
            .is_some_and(|token| scafra_foundation::same_secret(credential, token))
        {
            return Some(Arc::default());
        }
        return None;
    }

    if scheme.eq_ignore_ascii_case("basic") {
        let decoded = STANDARD.decode(credential).ok()?;
        let credentials = String::from_utf8(decoded).ok()?;
        let (username, password) = credentials.split_once(':')?;
        // Both parts are always compared, so the answer does not reveal which
        // of them was wrong.
        let same = |expected: Option<&str>, actual| {
            expected.is_some_and(|expected| scafra_foundation::same_secret(actual, expected))
        };
        let valid_username = same(config.basic.username.as_deref(), username);
        let valid_password = same(config.basic.password.as_deref(), password);
        if valid_username & valid_password {
            return Some(Arc::new(Principal {
                name: Some(username.to_owned()),
                ..Principal::default()
            }));
        }
    }
    None
}
