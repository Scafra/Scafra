//! JWT signature, standard claim, role, and scope validation.

use std::{
    collections::HashSet,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[cfg(feature = "jwks")]
use crate::remembered::SignedBy;
use crate::{
    authentication::Principal, config::JwtConfig, jwks::JwksCache, remembered::Remembered,
};
use jsonwebtoken::{decode, get_current_timestamp, Algorithm, DecodingKey, Validation};
use serde::Deserialize;
use serde_json::Value;

/// What is made once, because every request with a token needs it.
pub(super) struct Tokens {
    secret: Option<SharedSecret>,
    remembered: Remembered,
}

impl Tokens {
    pub(super) fn new(config: &JwtConfig) -> Self {
        let places = if config.enabled { config.remember } else { 0 };
        Self {
            secret: SharedSecret::new(config),
            remembered: Remembered::new(places),
        }
    }
}

/// Checks tokens that are signed with the secret of the application.
struct SharedSecret {
    key: DecodingKey,
    validation: Validation,
}

impl SharedSecret {
    fn new(config: &JwtConfig) -> Option<Self> {
        let secret = config.secret.as_deref()?;
        Some(Self {
            key: DecodingKey::from_secret(secret.as_bytes()),
            validation: validation(config, Algorithm::HS256),
        })
    }

    fn check(&self, token: &str) -> Option<(Principal, u64)> {
        principal(token, &self.key, &self.validation)
    }
}

/// The algorithm in the header of a token must be this one.
fn validation(config: &JwtConfig, algorithm: Algorithm) -> Validation {
    let mut validation = Validation::new(algorithm);
    validation.leeway = config.leeway_seconds;
    validation.validate_nbf = true;
    // `jsonwebtoken` compares a claim that is there. A token that does not say
    // who it is from, or for whom, has to be refused as well.
    let mut required = vec!["exp"];
    if let Some(issuer) = config.issuer_uri.as_deref() {
        validation.set_issuer(&[issuer]);
        required.push("iss");
    }
    if !config.audiences.is_empty() {
        validation.set_audience(&config.audiences);
        required.push("aud");
    }
    validation.set_required_spec_claims(&required);
    validation
}

/// Who the token is for, and until when it is good.
fn principal(token: &str, key: &DecodingKey, validation: &Validation) -> Option<(Principal, u64)> {
    let data = decode::<Claims>(token, key, validation).ok()?;
    // `jsonwebtoken` passes over a time below 0 or from 2^64 on, such as 1e25,
    // so a token that begins in a thousand years would be good now. Scafra
    // compares every time that is a number itself.
    match &data.claims.nbf {
        Value::Null => {}
        Value::Number(begins) => {
            let begins = begins.as_f64()?;
            let latest = get_current_timestamp().saturating_add(validation.leeway);
            if begins.is_nan() || begins > latest as f64 {
                return None;
            }
        }
        _ => return None,
    }
    // It is a second earlier than `jsonwebtoken`, which rounds. One that cannot
    // be read is not remembered.
    let ends = data.claims.exp.as_u64().unwrap_or_default();
    let good_until = match ends {
        0 => 0,
        ends => ends.saturating_add(validation.leeway).saturating_sub(1),
    };
    // `jsonwebtoken` has compared it as a number, also one with a fraction.
    let expires = expiry(&data.claims.exp, validation.leeway)?;
    let mut principal = principal_from_claims(data.claims);
    principal.ends = expires;
    Some((principal, good_until))
}

/// The time from which a socket that a token opened is closed. `None` inside
/// means never, for a time past what the computer can count.
fn expiry(exp: &Value, leeway: u64) -> Option<Option<SystemTime>> {
    let seconds = exp
        .as_f64()
        .filter(|seconds| seconds.is_finite() && *seconds >= 0.0)?;
    let after = Duration::try_from_secs_f64(seconds).ok();
    let after = after.and_then(|after| after.checked_add(Duration::from_secs(leeway)));
    Some(after.and_then(|after| UNIX_EPOCH.checked_add(after)))
}

pub(super) async fn validate_jwt(
    _config: &JwtConfig,
    tokens: &Tokens,
    _jwks_cache: &JwksCache,
    token: &str,
) -> Option<Arc<Principal>> {
    let fingerprint = tokens.remembered.fingerprint(token);
    let known = fingerprint.and_then(|fingerprint| tokens.remembered.find(&fingerprint));
    if let Some(secret) = &tokens.secret {
        if let Some(known) = known {
            return Some(known.principal);
        }
        let (principal, good_until) = secret.check(token)?;
        let principal = Arc::new(principal);
        if let Some(fingerprint) = fingerprint {
            let remembered = &tokens.remembered;
            remembered.keep(fingerprint, good_until, &principal, None);
        }
        return Some(principal);
    }
    #[cfg(feature = "jwks")]
    return Box::pin(async move {
        if let Some(known) = known {
            let signed_by = known.signed_by.as_ref()?;
            // The provider may have withdrawn the key since then.
            let key = crate::jwks::get_key(_jwks_cache, _config, &signed_by.kid).await?;
            if signature_key(&key, None).as_ref() == Some(&**signed_by) {
                return Some(known.principal);
            }
        }
        let (principal, good_until, signed_by) =
            validate_remote(_config, _jwks_cache, token).await?;
        let principal = Arc::new(principal);
        if let Some(fingerprint) = fingerprint {
            let signed_by = Some(Arc::new(signed_by));
            let remembered = &tokens.remembered;
            remembered.keep(fingerprint, good_until, &principal, signed_by);
        }
        Some(principal)
    })
    .await;
    #[cfg(not(feature = "jwks"))]
    None
}

#[cfg(feature = "jwks")]
async fn validate_remote(
    config: &JwtConfig,
    jwks_cache: &JwksCache,
    token: &str,
) -> Option<(Principal, u64, SignedBy)> {
    let header = jsonwebtoken::decode_header(token).ok()?;
    // Remote JWKS validation has a deliberately fixed RSA algorithm set.
    // Never pass a token-selected algorithm through without this check.
    if !matches!(
        header.alg,
        Algorithm::RS256 | Algorithm::RS384 | Algorithm::RS512
    ) {
        return None;
    }
    let kid = header.kid.as_deref()?;
    let key = crate::jwks::get_key(jwks_cache, config, kid).await?;
    let signed_by = signature_key(&key, Some(header.alg))?;
    let key = DecodingKey::from_rsa_components(&signed_by.n, &signed_by.e).ok()?;
    let (principal, good_until) = principal(token, &key, &validation(config, header.alg))?;
    Some((principal, good_until, signed_by))
}

/// The key, when it may be used for signatures. A token that is remembered
/// had its algorithm compared before.
#[cfg(feature = "jwks")]
fn signature_key(key: &crate::jwks::JwkKey, algorithm: Option<Algorithm>) -> Option<SignedBy> {
    let other = |name: &str| algorithm.is_some_and(|used| name != algorithm_name(used));
    if key.kty != "RSA"
        || key.alg.as_deref().is_some_and(other)
        || key
            .public_key_use
            .as_deref()
            .is_some_and(|key_use| key_use != "sig")
        || key
            .key_ops
            .as_ref()
            .is_some_and(|operations| !operations.iter().any(|operation| operation == "verify"))
    {
        return None;
    }
    Some(SignedBy {
        kid: key.kid.clone()?,
        n: key.n.clone()?,
        e: key.e.clone()?,
    })
}

#[cfg(feature = "jwks")]
fn algorithm_name(algorithm: Algorithm) -> &'static str {
    match algorithm {
        Algorithm::RS256 => "RS256",
        Algorithm::RS384 => "RS384",
        Algorithm::RS512 => "RS512",
        _ => "",
    }
}

/// What Scafra reads. A claim with a form that nobody expects says nothing.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Claims {
    exp: Value,
    nbf: Value,
    sub: Value,
    tenant: Value,
    roles: Value,
    role: Value,
    scope: Value,
    scp: Value,
}

fn principal_from_claims(claims: Claims) -> Principal {
    fn text(claim: Value) -> Option<String> {
        match claim {
            Value::String(text) => Some(text),
            _ => None,
        }
    }
    fn list(claim: Value) -> impl Iterator<Item = String> {
        let values = match claim {
            Value::Array(values) => values,
            _ => Vec::new(),
        };
        let texts = values.into_iter().filter_map(text);
        texts.filter(|text| !text.is_empty())
    }
    let mut roles = list(claims.roles).collect::<HashSet<_>>();
    match claims.role {
        Value::String(role) if !role.is_empty() => {
            roles.insert(role);
        }
        role => roles.extend(list(role)),
    }
    let mut scopes = list(claims.scp).collect::<HashSet<_>>();
    if let Value::String(scope) = &claims.scope {
        scopes.extend(scope.split_whitespace().map(str::to_owned));
    }
    Principal {
        is_jwt: true,
        name: text(claims.sub),
        tenant: text(claims.tenant),
        roles,
        scopes,
        ends: None,
    }
}
