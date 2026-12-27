//! Security configuration types, defaults, and deterministic validation.

use serde::{Deserialize, Serialize};
use std::fmt;

/// HTTP security defaults for a Scafra application.
#[derive(Clone, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SecurityConfig {
    /// Whether routes are closed.
    #[serde(default)]
    pub enabled: bool,
    /// Whether 404 is sent and not 403, so nobody learns that the address
    /// exists.
    #[serde(default)]
    pub hide_unauthorized: bool,
    /// Optional application-wide shared bearer credential. When security is
    /// enabled, configured values must not be empty or whitespace-only. Valid
    /// tokens are matched exactly and are not normalized.
    #[serde(default)]
    pub bearer_token: Option<String>,
    /// A user with a password in the configuration.
    #[serde(default)]
    pub basic: BasicAuthConfig,
    /// Paths that anybody may use.
    #[serde(default)]
    pub permit_all: Vec<String>,
    /// Tokens from a provider.
    #[serde(default)]
    pub jwt: JwtConfig,
    /// Logins that a browser keeps in a cookie.
    #[serde(default)]
    pub session: SessionConfig,
    /// Keys that programs send, made by the application.
    #[serde(default)]
    pub api_keys: ApiKeyConfig,
    /// Services that say who they are with a certificate, by a name in it, such
    /// as `spiffe://shop/orders`. A certificate with no name in this list is
    /// not a login, whoever has signed it.
    #[serde(default)]
    pub certificates: Vec<CertificateConfig>,
    /// How the passwords of local users are kept.
    #[serde(default)]
    pub passwords: PasswordConfig,
    /// Where the audit log goes.
    #[serde(default)]
    pub audit: AuditConfig,
}

/// What a service with a certificate may do.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct CertificateConfig {
    /// A name in the certificate, as a whole: `spiffe://shop/orders`, or a
    /// host such as `orders.shop.internal`.
    pub name: String,
    /// The roles of the service.
    #[serde(default)]
    pub roles: Vec<String>,
    /// The scopes of the service.
    #[serde(default)]
    pub scopes: Vec<String>,
    /// The customer that the service works for, when it works for one.
    #[serde(default)]
    pub tenant: Option<String>,
}

/// Logins that a browser keeps in a cookie. Needs the feature `sessions`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct SessionConfig {
    /// Whether logins can be kept in a cookie.
    pub enabled: bool,
    /// The name of the cookie. `__Host-` is put before it, so that no other
    /// host can set it, unless `secure` is `false`.
    pub cookie: String,
    /// A session ends when it has not been used for this long.
    pub idle_timeout_seconds: u64,
    /// A login lasts at most this long.
    pub lifetime_seconds: u64,
    /// Keeps the cookie when the browser is closed.
    pub persistent: bool,
    /// Only `false` for a browser that refuses such cookies on `localhost`.
    /// Not allowed in a profile for production.
    pub secure: bool,
    /// When the browser sends the cookie along from another site.
    pub same_site: SameSite,
    /// Where a person who opens a protected page is sent, such as `/login`.
    pub login_path: Option<String>,
    /// Other sites whose pages may send forms and requests with the cookie,
    /// such as `https://admin.example.com`.
    pub trusted_origins: Vec<String>,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            cookie: "session".to_owned(),
            idle_timeout_seconds: 30 * 60,
            lifetime_seconds: 12 * 60 * 60,
            persistent: false,
            secure: true,
            same_site: SameSite::Lax,
            login_path: None,
            trusted_origins: Vec::new(),
        }
    }
}

/// Keys for programs. Needs the crate `scafra-keys`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct ApiKeyConfig {
    /// Whether API keys are accepted.
    pub enabled: bool,
    /// The header that a program sends its key in.
    pub header: String,
    /// How each key begins, so that people and tools that look for lost
    /// secrets recognise it.
    pub prefix: String,
    /// How long a key can be used when nothing else is said, and at most.
    pub max_days: u32,
}

impl Default for ApiKeyConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            header: "X-Api-Key".to_owned(),
            prefix: "key".to_owned(),
            max_days: 365,
        }
    }
}

impl ApiKeyConfig {
    fn validate(&self) -> Result<(), &'static str> {
        if !self.enabled {
            return Ok(());
        }
        let is_word = |text: &str, others: &[u8]| {
            !text.is_empty()
                && text
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || others.contains(&byte))
        };
        if !is_word(&self.header, b"-") {
            return Err("api_keys.header must be the name of a header, such as `X-Api-Key`");
        }
        if ["authorization", "cookie"].contains(&self.header.to_ascii_lowercase().as_str()) {
            return Err("api_keys.header must be a header that has no other use");
        }
        if !is_word(&self.prefix, b"") || self.prefix.len() > 20 {
            return Err("api_keys.prefix must be at most 20 letters and digits");
        }
        if !(1..=3650).contains(&self.max_days) {
            return Err("api_keys.max_days must be between 1 and 3650");
        }
        Ok(())
    }
}

/// Whether the cookie is sent when a link on another site is followed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum SameSite {
    /// It is, but not with forms and scripts of another site.
    #[default]
    Lax,
    /// Never, also not when a link is followed.
    Strict,
}

impl SessionConfig {
    fn validate(&self) -> Result<(), &'static str> {
        if !self.enabled {
            return Ok(());
        }
        if self.cookie.is_empty()
            || !self
                .cookie
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        {
            return Err("session.cookie must contain only letters, digits, `-` and `_`");
        }
        if !(60..=30 * 86_400).contains(&self.idle_timeout_seconds) {
            return Err("session.idle_timeout_seconds must be between 60 and 2592000 seconds");
        }
        if !(self.idle_timeout_seconds..=365 * 86_400).contains(&self.lifetime_seconds) {
            return Err(
                "session.lifetime_seconds must be at least the idle timeout and at most 31536000",
            );
        }
        if self
            .login_path
            .as_deref()
            .is_some_and(|path| !path.starts_with('/') || path.starts_with("//"))
        {
            return Err("session.login_path must be a path such as `/login`");
        }
        if self.trusted_origins.iter().any(|origin| {
            !["https://", "http://"].iter().any(|scheme| {
                origin
                    .strip_prefix(scheme)
                    .is_some_and(|host| !host.is_empty() && !host.contains(['/', '*', ' ']))
            })
        }) {
            return Err(
                "session.trusted_origins must be origins such as `https://admin.example.com`",
            );
        }
        Ok(())
    }
}

/// The cost of a password hash with Argon2id. A password with a lower cost
/// gets a new hash the next time it is used.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct PasswordConfig {
    /// The memory that one hash takes.
    pub memory_kib: u32,
    /// How often the memory is gone through.
    pub iterations: u32,
    /// How many threads take part.
    pub parallelism: u32,
    /// Shorter passwords are refused.
    pub min_length: usize,
}

impl Default for PasswordConfig {
    /// What OWASP recommends.
    fn default() -> Self {
        Self {
            memory_kib: 19 * 1024,
            iterations: 2,
            parallelism: 1,
            min_length: 10,
        }
    }
}

impl PasswordConfig {
    fn validate(&self) -> Result<(), &'static str> {
        if !(1..=64).contains(&self.parallelism)
            || !(1..=100).contains(&self.iterations)
            || !(8 * 1024..=4 * 1024 * 1024).contains(&self.memory_kib)
        {
            return Err(
                "passwords must use 8192 to 4194304 KiB of memory, 1 to 100 iterations and 1 to 64 lanes",
            );
        }
        if !(8..=128).contains(&self.min_length) {
            return Err("passwords.min_length must be between 8 and 128");
        }
        Ok(())
    }
}

/// Where events about logins and access are kept. They are always in the log.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct AuditConfig {
    /// Adds each event to the table `scafra_audit` in the main database.
    pub database: bool,
}

impl fmt::Debug for SecurityConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SecurityConfig")
            .field("enabled", &self.enabled)
            .field("hide_unauthorized", &self.hide_unauthorized)
            .field(
                "bearer_token",
                &self.bearer_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field("basic", &self.basic)
            .field("permit_all", &self.permit_all)
            .field("jwt", &self.jwt)
            .field("session", &self.session)
            .field("api_keys", &self.api_keys)
            .field("certificates", &self.certificates)
            .field("passwords", &self.passwords)
            .field("audit", &self.audit)
            .finish()
    }
}

/// JWT resource-server configuration.
#[derive(Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct JwtConfig {
    /// Whether tokens are accepted.
    #[serde(default)]
    pub enabled: bool,
    /// HMAC secret for local HS256 validation.
    #[serde(default, skip_serializing)]
    pub secret: Option<String>,
    /// OIDC issuer used for discovery and `iss` validation.
    #[serde(default)]
    pub issuer_uri: Option<String>,
    /// Direct JWKS endpoint; avoids issuer discovery when supplied.
    #[serde(default)]
    pub jwk_set_uri: Option<String>,
    /// The token must be for one of these.
    #[serde(default)]
    pub audiences: Vec<String>,
    /// Scopes required on every authenticated JWT request unless a route is
    /// explicitly public.
    #[serde(default)]
    pub required_scopes: Vec<String>,
    /// Accepted clock skew for expiry and not-before claims, in seconds (0..=300).
    #[serde(default = "default_leeway_seconds")]
    pub leeway_seconds: u64,
    /// Remote key freshness window, in seconds (1..=86400).
    #[serde(default = "default_cache_ttl_seconds")]
    pub cache_ttl_seconds: u64,
    /// Minimum interval between refresh attempts, in seconds (1..=3600).
    #[serde(default = "default_refresh_cooldown_seconds")]
    pub refresh_cooldown_seconds: u64,
    /// Remote provider connection deadline, in milliseconds (1..=300000).
    #[serde(default = "default_connect_timeout_ms")]
    pub connect_timeout_ms: u64,
    /// Total discovery and key retrieval deadline, in milliseconds (1..=300000).
    #[serde(default = "default_request_timeout_ms")]
    pub request_timeout_ms: u64,
    /// How many tokens are remembered after their signature was checked, until
    /// they end (0..=100000). 0 checks the signature for each request.
    #[serde(default = "default_remember")]
    pub remember: usize,
}

fn default_remember() -> usize {
    1000
}
fn default_cache_ttl_seconds() -> u64 {
    300
}
fn default_leeway_seconds() -> u64 {
    60
}
fn default_refresh_cooldown_seconds() -> u64 {
    30
}
fn default_connect_timeout_ms() -> u64 {
    2000
}
fn default_request_timeout_ms() -> u64 {
    5000
}

impl Default for JwtConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            secret: None,
            issuer_uri: None,
            jwk_set_uri: None,
            audiences: Vec::new(),
            required_scopes: Vec::new(),
            leeway_seconds: default_leeway_seconds(),
            cache_ttl_seconds: default_cache_ttl_seconds(),
            refresh_cooldown_seconds: default_refresh_cooldown_seconds(),
            connect_timeout_ms: default_connect_timeout_ms(),
            request_timeout_ms: default_request_timeout_ms(),
            remember: default_remember(),
        }
    }
}

impl JwtConfig {
    pub(super) fn validate_remote_policy(&self) -> Result<(), &'static str> {
        if !(1..=86400).contains(&self.cache_ttl_seconds) {
            return Err("JWT cache_ttl_seconds must be between 1 and 86400 seconds");
        }
        if !(1..=3600).contains(&self.refresh_cooldown_seconds)
            || self.refresh_cooldown_seconds > self.cache_ttl_seconds
        {
            return Err("JWT refresh_cooldown_seconds must be between 1 and 3600 seconds and not exceed cache_ttl_seconds");
        }
        if !(1..=300000).contains(&self.connect_timeout_ms) {
            return Err("JWT connect_timeout_ms must be between 1 and 300000 milliseconds");
        }
        if !(1..=300000).contains(&self.request_timeout_ms)
            || self.connect_timeout_ms > self.request_timeout_ms
        {
            return Err("JWT request_timeout_ms must be between 1 and 300000 milliseconds and not be less than connect_timeout_ms");
        }
        if self.remember > 100_000 {
            return Err("JWT remember must be between 0 and 100000 tokens");
        }
        Ok(())
    }

    fn has_remote_policy_override(&self) -> bool {
        self.cache_ttl_seconds != default_cache_ttl_seconds()
            || self.refresh_cooldown_seconds != default_refresh_cooldown_seconds()
            || self.connect_timeout_ms != default_connect_timeout_ms()
            || self.request_timeout_ms != default_request_timeout_ms()
    }
}

impl fmt::Debug for JwtConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("JwtConfig")
            .field("enabled", &self.enabled)
            .field("secret", &self.secret.as_ref().map(|_| "[REDACTED]"))
            .field(
                "issuer_uri",
                &self.issuer_uri.as_ref().map(|_| "[REDACTED]"),
            )
            .field(
                "jwk_set_uri",
                &self.jwk_set_uri.as_ref().map(|_| "[REDACTED]"),
            )
            .field("audiences", &self.audiences)
            .field("required_scopes", &self.required_scopes)
            .field("leeway_seconds", &self.leeway_seconds)
            .field("cache_ttl_seconds", &self.cache_ttl_seconds)
            .field("refresh_cooldown_seconds", &self.refresh_cooldown_seconds)
            .field("connect_timeout_ms", &self.connect_timeout_ms)
            .field("request_timeout_ms", &self.request_timeout_ms)
            .field("remember", &self.remember)
            .finish()
    }
}

/// HTTP Basic credentials.
#[derive(Clone, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct BasicAuthConfig {
    /// The name of the user.
    #[serde(default)]
    pub username: Option<String>,
    /// The password. Set it with an environment variable.
    #[serde(default, skip_serializing)]
    pub password: Option<String>,
}

impl fmt::Debug for BasicAuthConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("BasicAuthConfig")
            .field("username", &self.username.as_ref().map(|_| "[REDACTED]"))
            .field("password", &self.password.as_ref().map(|_| "[REDACTED]"))
            .finish()
    }
}

impl SecurityConfig {
    /// Check that enabled authentication has a complete, usable configuration.
    ///
    /// Empty and whitespace-only configured bearer tokens are rejected. A
    /// valid bearer token retains its exact configured value for matching.
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.enabled
            && self.bearer_token.is_none()
            && (self.basic.username.is_none() || self.basic.password.is_none())
            && !self.jwt.enabled
            && !self.session.enabled
            && !self.api_keys.enabled
            && self.certificates.is_empty()
        {
            return Err("a bearer token or complete basic credentials are required");
        }
        if self.enabled
            && self
                .bearer_token
                .as_deref()
                .is_some_and(|token| token.trim().is_empty())
        {
            return Err("the bearer token must not be empty or whitespace-only");
        }
        if self.enabled
            && ((self.basic.username.is_some() && self.basic.username.as_deref() == Some(""))
                || (self.basic.password.is_some() && self.basic.password.as_deref() == Some("")))
        {
            return Err("basic credentials must not be empty");
        }
        if self.enabled && (self.basic.username.is_some() != self.basic.password.is_some()) {
            return Err("basic authentication requires both username and password");
        }
        let mut names = std::collections::HashSet::new();
        for certificate in &self.certificates {
            if certificate.name.trim().is_empty() || !names.insert(&certificate.name) {
                return Err("each entry of `certificates` needs a `name` of its own");
            }
        }
        self.session.validate()?;
        self.api_keys.validate()?;
        self.passwords.validate()?;
        validate_capabilities(&self.jwt)?;
        if self.jwt.leeway_seconds > 300 {
            return Err("JWT leeway_seconds must be between 0 and 300 seconds");
        }
        self.jwt.validate_remote_policy()?;
        #[cfg(feature = "jwt")]
        if self.jwt.enabled {
            validate_jwt_config(&self.jwt)?;
        }
        Ok(())
    }

    /// Whether a path exactly matches one of the configured `permit_all` paths.
    pub fn is_permitted(&self, path: &str) -> bool {
        self.permit_all.iter().any(|permitted| permitted == path)
    }
}

// Check intent even when authentication is disabled: unavailable verification
// must never be accepted as a harmless configuration fallback.
pub(super) fn validate_capabilities(config: &JwtConfig) -> Result<(), &'static str> {
    if !cfg!(feature = "jwt")
        && (config.enabled
            || config.secret.is_some()
            || config.issuer_uri.is_some()
            || config.jwk_set_uri.is_some()
            || !config.audiences.is_empty()
            || !config.required_scopes.is_empty()
            || config.leeway_seconds != default_leeway_seconds()
            || config.remember != default_remember()
            || config.has_remote_policy_override())
    {
        return Err("JWT configuration requires the `jwt` feature");
    }
    if !cfg!(feature = "jwks")
        && (config.has_remote_policy_override()
            || config.jwk_set_uri.is_some()
            || (config.issuer_uri.is_some() && config.secret.is_none()))
    {
        return Err("remote JWT configuration requires the `jwks` feature");
    }
    Ok(())
}

#[cfg(feature = "jwt")]
pub(super) fn validate_jwt_config(config: &JwtConfig) -> Result<(), &'static str> {
    if config.secret.is_none() && config.issuer_uri.is_none() && config.jwk_set_uri.is_none() {
        return Err("JWT requires secret, issuer_uri, or jwk_set_uri");
    }
    if config
        .secret
        .as_deref()
        .is_some_and(|secret| secret.trim().is_empty())
    {
        return Err("the JWT secret must not be empty");
    }
    if config.secret.is_some() && config.jwk_set_uri.is_some() {
        return Err("JWT secret cannot be combined with remote JWKS configuration");
    }

    if config
        .issuer_uri
        .as_deref()
        .is_some_and(|issuer| !valid_provider_url(issuer, true))
    {
        return Err("JWT issuer_uri must be a valid HTTP(S) URL");
    }
    if config
        .jwk_set_uri
        .as_deref()
        .is_some_and(|uri| !valid_provider_url(uri, false))
    {
        return Err("JWT jwk_set_uri must be a valid HTTP(S) URL");
    }
    if config
        .audiences
        .iter()
        .any(|audience| audience.trim().is_empty())
    {
        return Err("JWT audiences must not contain empty or whitespace-only values");
    }
    if config
        .required_scopes
        .iter()
        .any(|scope| scope.trim().is_empty())
    {
        return Err("JWT required_scopes must not contain empty or whitespace-only values");
    }
    Ok(())
}

/// Restrict provider URLs to the HTTP schemes used by the existing client.
/// Credentials and fragments are never meaningful for discovery or JWKS URLs.
#[cfg(feature = "jwt")]
pub(super) fn valid_provider_url(value: &str, issuer: bool) -> bool {
    let Ok(url) = url::Url::parse(value) else {
        return false;
    };
    matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
        && (!issuer || url.query().is_none())
}
