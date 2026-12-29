//! Configurable HTTP authentication and route authorization for Scafra.
//!
//! The public API stays at the crate root: [`SecurityConfig`] and related
//! configuration types describe authenticators, [`AuthorizationPolicy`] and
//! [`RouteAuthorizationMetadata`] describe route requirements, and [`layer`]
//! or [`layer_with_route_policies`] applies them to an Axum router.
//!
//! Internally, configuration, policy matching, HTTP middleware, credential
//! authentication, JWT validation, and JWKS retrieval live in separate
//! modules. Security is disabled by default. When enabled, bearer tokens,
//! HTTP Basic credentials, and JWTs validated with HS256 or RSA JWKS are
//! supported when selected. Authentication and authorization failures are denied; malformed
//! or unsupported credentials do not grant access. Shared bearer and Basic
//! credentials authenticate requests but do not provide roles or scopes.
//! By default remote RSA keys are cached per router state for five minutes. Unknown `kid`
//! values trigger a bounded refresh, with a 30-second default cooldown, and expired
//! keys are never used after a failed refresh. Discovery and JWKS requests have
//! configurable bounded timeouts and a fixed maximum response size. These
//! operational policies are configured through [`JwtConfig`]; signature and
//! required-claim validation remain mandatory.
//! Credential-bearing configuration types redact tokens, usernames, passwords,
//! HMAC secrets, and issuer/JWKS URLs from their `Debug` output.
//! When application security is enabled, configured bearer tokens must not be
//! empty or whitespace-only and valid values continue to use exact matching.

//!
//! Cargo features are opt-in: the empty default provides Basic and shared
//! bearer authentication; `jwt` adds local HS256 verification (including issuer
//! and audience checks), and `jwks` adds bounded HTTP discovery and remote RSA
//! verification. `jwks` implies `jwt`; `standard` enables both for migration.
//! Call [`SecurityConfig::validate`] before serving. Configuration requesting an
//! unavailable verifier is rejected even when JWT authentication is disabled.
//! Unsupported verifier intent never falls back to another authenticator.
//! Authorization declarations retain their root paths and are shared with
//! HTTP-only code through `scafra-foundation`.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod audit;
mod authentication;
mod config;
mod identity;
#[cfg(feature = "jwks")]
mod jwks;
#[cfg(not(feature = "jwks"))]
mod jwks {
    // No cache or HTTP client is created for local authentication.
    pub(super) struct JwksCache;
    impl JwksCache {
        pub(super) fn new(_config: &crate::config::JwtConfig) -> Self {
            Self
        }
    }
}
#[cfg(feature = "jwt")]
mod jwt;
mod middleware;
#[cfg(feature = "passwords")]
mod passwords;
mod policy;
#[cfg(feature = "jwt")]
mod remembered;
#[cfg(feature = "tokens")]
pub mod tokens;
#[cfg(feature = "totp")]
pub mod totp;

#[doc(hidden)]
pub use audit::record as record_audit_event;
pub use audit::{Audit, AuditError, AuditEvent, AuditSink};
pub use config::{
    ApiKeyConfig, AuditConfig, BasicAuthConfig, JwtConfig, PasswordConfig, SameSite,
    SecurityConfig, SessionConfig,
};
#[doc(hidden)]
pub use identity::{allow, caller, carry_caller};
pub use identity::{AccessDenied, Authenticate, AuthenticationError, Authenticators, CurrentUser};
#[cfg(feature = "test")]
pub use middleware::TestUser;
pub use middleware::{
    authorize_route, context_layer, context_layer_with, guard_axum_router, layer,
    layer_with_route_policies, recognise_caller, SecurityContext,
};
#[cfg(feature = "passwords")]
pub use passwords::{PasswordCheck, PasswordError, Passwords};
pub use policy::{
    AuthorizationMode, AuthorizationPolicy, ControllerAuthorizationRegistration,
    RouteAuthorizationMetadata,
};
