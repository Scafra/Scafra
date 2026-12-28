//! Keys that programs send in a header.
//!
//! ```yaml
//! security:
//!   enabled: true
//!   api_keys:
//!     enabled: true
//! ```
//!
//! ```ignore
//! #[post("/keys")]
//! #[authenticated]
//! async fn new_key(keys: ApiKeys, user: CurrentUser) -> Result<Json<NewApiKey>> {
//!     let key = NewKey::for_user(&user)?.named("build server").with_scopes(["orders:read"]);
//!     Ok(Json(keys.create(key).await?))
//! }
//! ```
//!
//! The answer has the secret, which can not be read again: the table
//! `scafra_api_keys` only has its fingerprint. A program sends it as
//! `X-Api-Key`, and the route sees [`CurrentUser`] with the name of the user and
//! the scopes of the key. It has no roles, so `#[roles]` refuses it.

use std::{future::Future, pin::Pin, time::Duration};

use axum::http::{request::Parts, HeaderName, HeaderValue};
use scafra::{
    data::{DefaultDriver, Driver, Fields},
    extension::Extension,
    prelude::*,
    security::{ApiKeyConfig, Authenticate, AuthenticationError},
};
use scafra_security::{tokens, AuditEvent};
use serde::{Deserialize, Serialize};

/// The statements that make the table, for every database.
pub const TABLE: &str = "create table if not exists scafra_api_keys (
    id varchar(43) not null primary key,
    fingerprint varchar(64) not null unique,
    user_name varchar(200) not null,
    tenant varchar(63),
    name varchar(200) not null,
    scopes text not null,
    created bigint not null,
    expires bigint not null,
    used bigint
);
create index scafra_api_keys_user on scafra_api_keys (user_name)";

/// `used` is written at most this often for one key.
const USED_EVERY: i64 = 60 * 1000;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// What a key will be. See [`ApiKeys::create`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewKey {
    user: String,
    tenant: Option<String>,
    name: String,
    scopes: Vec<String>,
    lasts: Option<Duration>,
}

impl NewKey {
    /// A key that acts as this user, without the roles.
    pub fn for_user(user: &CurrentUser) -> Result<Self, DataError> {
        let name = user.name().ok_or(DataError::Unsupported(
            "an API key needs a user with a name",
        ))?;
        Ok(Self {
            tenant: user.tenant().map(str::to_owned),
            ..Self::for_name(name)
        })
    }

    /// A key for a user that is not signed in, or for another service.
    pub fn for_name(user: impl Into<String>) -> Self {
        Self {
            user: user.into(),
            tenant: None,
            name: String::new(),
            scopes: Vec::new(),
            lasts: None,
        }
    }

    /// What people see in the list of keys.
    pub fn named(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    /// What the key can be used for. Without a scope it only says who calls.
    /// Compare with what the user may do before you take them from a request.
    pub fn with_scopes<I: Into<String>>(mut self, scopes: impl IntoIterator<Item = I>) -> Self {
        self.scopes = scopes.into_iter().map(Into::into).collect();
        self
    }

    /// Ends earlier than `security.api_keys.max_days`.
    pub fn expires_in(mut self, time: Duration) -> Self {
        self.lasts = Some(time);
        self
    }
}

/// A key as the application knows it, without the secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiKey {
    /// Finds the key again. It is not secret.
    pub id: String,
    /// The user that it belongs to.
    pub user: String,
    /// What the user calls it.
    pub name: String,
    /// What the key may do.
    pub scopes: Vec<String>,
    /// Milliseconds since 1970, as the other times.
    pub created: i64,
    /// Seconds since 1970.
    pub expires: i64,
    /// To the minute. `None` when the key was never used.
    pub used: Option<i64>,
}

/// The only answer that has the secret.
#[derive(Clone, Serialize)]
pub struct NewApiKey {
    /// What is kept of the key.
    #[serde(flatten)]
    pub key: ApiKey,
    /// Show it once, and do not keep it.
    pub secret: String,
}

impl std::fmt::Debug for NewApiKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("NewApiKey")
            .field("key", &self.key)
            .finish_non_exhaustive()
    }
}

/// The keys of every user.
pub struct ApiKeys<D: Driver = DefaultDriver> {
    database: Db<D>,
    config: ApiKeyConfig,
    header: HeaderName,
    clock: Clock,
    audit: Audit,
}

impl<D: Driver> Clone for ApiKeys<D> {
    fn clone(&self) -> Self {
        Self {
            database: self.database.clone(),
            config: self.config.clone(),
            header: self.header.clone(),
            clock: self.clock.clone(),
            audit: self.audit.clone(),
        }
    }
}

impl<D: Driver> std::fmt::Debug for ApiKeys<D> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ApiKeys")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

fn scopes_of(text: &str) -> Vec<String> {
    text.split_whitespace().map(str::to_owned).collect()
}

fn key_from<D: Driver>(row: &Fields<D>) -> Result<ApiKey, DataError> {
    Ok(ApiKey {
        id: row.text("id")?,
        user: row.text("user_name")?,
        name: row.text("name")?,
        scopes: scopes_of(&row.text("scopes")?),
        created: row.integer("created")?,
        expires: row.integer("expires")?,
        used: row.optional_integer("used")?,
    })
}

impl<D: Driver> ApiKeys<D> {
    /// Makes a key. The secret part is in the answer and nowhere else.
    pub async fn create(&self, new: NewKey) -> Result<NewApiKey, DataError> {
        if new
            .scopes
            .iter()
            .any(|scope| scope.is_empty() || scope.contains(char::is_whitespace))
        {
            return Err(DataError::Unsupported(
                "a scope of an API key cannot be empty or have spaces",
            ));
        }
        let random = || tokens::generate().map_err(|error| DataError::Other(Box::new(error)));
        let secret = format!("{}_{}", self.config.prefix, random()?);
        let now = self.clock.unix_millis();
        let longest = DAY * self.config.max_days;
        let lasts = new.lasts.map_or(longest, |lasts| lasts.min(longest));
        let key = ApiKey {
            id: random()?,
            user: new.user,
            name: new.name,
            scopes: new.scopes,
            created: now,
            expires: now.saturating_add(i64::try_from(lasts.as_millis()).unwrap_or(i64::MAX)),
            used: None,
        };
        self.database
            .statement(
                "insert into scafra_api_keys \
                 (id, fingerprint, user_name, tenant, name, scopes, created, expires) \
                 values (?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(&*key.id)
            .bind(tokens::fingerprint(&secret))
            .bind(&*key.user)
            .bind(new.tenant)
            .bind(&*key.name)
            .bind(key.scopes.join(" "))
            .bind(key.created)
            .bind(key.expires)
            .execute()
            .await?;
        self.record("api_key_created", &key.user, &key.id).await;
        Ok(NewApiKey { key, secret })
    }

    /// The keys of a user, also those that have run out, the newest first.
    pub async fn of(&self, user: &str) -> Result<Vec<ApiKey>, DataError> {
        let rows = self
            .database
            .statement(
                "select id, user_name, name, scopes, created, expires, used \
                 from scafra_api_keys where user_name = ? order by created desc, id",
            )
            .bind(user)
            .fetch_all()
            .await?;
        rows.iter().map(key_from).collect()
    }

    /// Ends a key at once. It must belong to the user.
    pub async fn revoke(&self, user: &str, id: &str) -> Result<(), DataError> {
        let removed = self
            .database
            .statement("delete from scafra_api_keys where id = ? and user_name = ?")
            .bind(id)
            .bind(user)
            .execute()
            .await?;
        if removed == 0 {
            return Err(DataError::NotFound);
        }
        self.record("api_key_revoked", user, id).await;
        Ok(())
    }

    /// Ends every key of a user, such as when the account is closed.
    pub async fn revoke_all(&self, user: &str) -> Result<u64, DataError> {
        let removed = self
            .database
            .statement("delete from scafra_api_keys where user_name = ?")
            .bind(user)
            .execute()
            .await?;
        self.record("api_keys_revoked", user, "").await;
        Ok(removed)
    }

    /// Who a secret belongs to. `None` when there is no such key, or it has run
    /// out. The header of a request is checked without it.
    pub async fn check(&self, secret: &str) -> Result<Option<CurrentUser>, DataError> {
        let ours = secret
            .strip_prefix(&*self.config.prefix)
            .and_then(|rest| rest.strip_prefix('_'))
            .is_some_and(|random| random.len() == 43);
        if !ours {
            return Ok(None);
        }
        let now = self.clock.unix_millis();
        let row = self
            .database
            .statement(
                "select id, user_name, tenant, scopes, expires, used from scafra_api_keys \
                 where fingerprint = ? and expires > ?",
            )
            .bind(tokens::fingerprint(secret))
            .bind(now)
            .fetch_optional()
            .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        // A web socket that the key opened is closed when the key runs out.
        let ends = scafra::clock::from_millis(row.integer("expires")?);
        let mut user = CurrentUser::new(row.text("user_name")?)
            .with_scopes(scopes_of(&row.text("scopes")?))
            .with_expiry(ends);
        if let Some(tenant) = row.optional_text("tenant")? {
            user = user.with_tenant(tenant);
        }
        let used = row.optional_integer("used")?;
        if used.is_none_or(|used| now.saturating_sub(used) >= USED_EVERY) {
            let noted = self
                .database
                .statement("update scafra_api_keys set used = ? where id = ?")
                .bind(now)
                .bind(row.text("id")?)
                .execute()
                .await;
            if let Err(error) = noted {
                tracing::warn!(%error, "the use of an API key was not noted");
            }
        }
        Ok(Some(user))
    }

    async fn record(&self, kind: &'static str, user: &str, id: &str) {
        let by = CurrentUser::current();
        let by = by.as_ref().and_then(CurrentUser::name).unwrap_or(user);
        let event = AuditEvent::new(kind).user_name(by).target(user);
        self.audit.record(event.detail(id)).await;
    }
}

impl<D: Driver> Authenticate for ApiKeys<D> {
    fn authenticate<'a>(
        &'a self,
        parts: &'a Parts,
    ) -> Pin<Box<dyn Future<Output = Result<Option<CurrentUser>, AuthenticationError>> + Send + 'a>>
    {
        Box::pin(async move {
            let Some(secret) = parts.headers.get(&self.header) else {
                return Ok(None);
            };
            match secret.to_str() {
                Ok(secret) => Ok(self.check(secret).await?),
                Err(_) => Ok(None),
            }
        })
    }

    fn challenge(&self) -> HeaderValue {
        HeaderValue::from_static("ApiKey")
    }
}

impl<D: Driver> AsyncResource for ApiKeys<D> {
    type ShutdownError = std::convert::Infallible;

    async fn shutdown(
        &self,
        _reason: ShutdownReason,
        _policy: ShutdownPolicy,
    ) -> Result<(), Self::ShutdownError> {
        Ok(())
    }
}

/// Accepts keys on every route that needs a user.
#[provides(keep, when = "security.api_keys.enabled")]
pub async fn api_keys(
    database: Db,
    clock: Clock,
    audit: Audit,
    extension: Extension,
) -> Result<ApiKeys, DataError> {
    let ready = extension.table(&database, "scafra_api_keys", TABLE).await;
    ready?;
    let config = extension
        .config()
        .map_err(|error| DataError::Other(Box::new(error)))?;
    let config = config.security.api_keys.clone();
    let header = HeaderName::from_bytes(config.header.as_bytes())
        .map_err(|error| DataError::Other(Box::new(error)))?;
    let keys = ApiKeys {
        database,
        config,
        header,
        clock,
        audit,
    };
    extension.authenticate_with(keys.clone());
    Ok(keys)
}
