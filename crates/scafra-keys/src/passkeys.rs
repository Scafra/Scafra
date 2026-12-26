//! Logins without a password.
//!
//! ```yaml
//! passkeys:
//!   domain: example.com
//!   origins: ["https://example.com"]
//! ```
//!
//! Each of the two ceremonies has a beginning and an end. The browser does the
//! work between them:
//!
//! ```ignore
//! #[post("/account/passkeys/begin")]
//! #[authenticated]
//! async fn begin(passkeys: Passkeys, user: CurrentUser) -> Result<Json<Challenge>> {
//!     Ok(Json(passkeys.begin_registration(&user).await?))
//! }
//!
//! #[post("/account/passkeys")]
//! #[authenticated]
//! async fn add(passkeys: Passkeys, user: CurrentUser, Json(answer): Json<Answer>) -> Result<Json<Passkey>> {
//!     Ok(Json(passkeys.finish_registration(&user, "My phone", answer).await?))
//! }
//!
//! #[post("/login/passkey/begin")]
//! #[public]
//! async fn begin_login(passkeys: Passkeys) -> Result<Json<Challenge>> {
//!     Ok(Json(passkeys.begin_login().await?))
//! }
//!
//! #[post("/login/passkey")]
//! #[public]
//! async fn login(passkeys: Passkeys, session: Session, Json(answer): Json<Answer>) -> Result<NoContent> {
//!     let user = passkeys.finish_login(answer).await?;
//!     session.login(CurrentUser::new(user))?;
//!     Ok(NoContent)
//! }
//! ```
//!
//! ```js
//! async function register() {
//!   const { ceremony, options } = await post("/account/passkeys/begin");
//!   const publicKey = PublicKeyCredential.parseCreationOptionsFromJSON(options);
//!   const credential = (await navigator.credentials.create({ publicKey })).toJSON();
//!   await post("/account/passkeys", { ceremony, credential });
//! }
//!
//! async function login() {
//!   const { ceremony, options } = await post("/login/passkey/begin");
//!   const publicKey = PublicKeyCredential.parseRequestOptionsFromJSON(options);
//!   const credential = (await navigator.credentials.get({ publicKey })).toJSON();
//!   await post("/login/passkey", { ceremony, credential });
//! }
//! ```
//!
//! A login does not ask for a name, because the passkey knows it. So nobody can
//! find out who has an account. The device always checks that the user is there,
//! with a fingerprint, a face or a code, which makes a passkey two factors.

use std::time::Duration;

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use scafra::{
    data::{DefaultDriver, Driver},
    extension::Extension,
    prelude::*,
};
use scafra_security::{tokens, AuditEvent};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::Value;
use url::Url;
use uuid::Uuid;
use webauthn_rs::{
    prelude::{
        CredentialID, DiscoverableAuthentication, PasskeyRegistration, PublicKeyCredential,
        RegisterPublicKeyCredential, WebauthnError,
    },
    Webauthn, WebauthnBuilder,
};

/// The statements that make the tables, for every database.
pub const TABLE: &str = "create table if not exists scafra_passkeys (
    id varchar(64) not null primary key,
    user_name varchar(200) not null,
    user_handle varchar(36) not null,
    name varchar(200) not null,
    credential text not null,
    created bigint not null,
    used bigint
);
create index scafra_passkeys_user on scafra_passkeys (user_name)";

/// What the application asked a browser, until it answers.
pub const CHALLENGES: &str = "create table if not exists scafra_passkey_challenges (
    id varchar(64) not null primary key,
    user_name varchar(200),
    state text not null,
    expires bigint not null
);
create index scafra_passkey_challenges_expires on scafra_passkey_challenges (expires)";

/// How long a person has.
const PATIENCE: Duration = Duration::from_secs(5 * 60);

/// Settings under `passkeys`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, Config)]
#[config(prefix = "passkeys")]
#[serde(default)]
pub struct PasskeySettings {
    /// What the passkeys belong to, such as `example.com`. They work on it and
    /// what is below it, and are lost when it changes. `localhost` when it is
    /// empty, except in production.
    pub domain: String,
    /// Where the pages are, such as `https://shop.example.com`. `https://` and
    /// the domain when it is empty.
    pub origins: Vec<String>,
    /// What the device calls the application. Its domain when it is empty.
    pub name: String,
}

/// Why a passkey was not made or not accepted.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum PasskeyError {
    /// The answer does not belong to a question of this application, or came
    /// too late.
    #[error("there is no such challenge")]
    NoChallenge,
    /// The passkey is not known, or did not prove what it should.
    #[error("the passkey was not accepted: {0}")]
    Refused(#[source] WebauthnError),
    /// A passkey needs a name.
    #[error("the user needs a name")]
    NoName,
    /// The section `passkeys` of the configuration is not valid.
    #[error("set `passkeys.domain` to the domain of the application, and `passkeys.origins` to addresses on it: {0}")]
    Settings(String),
    /// The database did not answer as it should.
    #[error(transparent)]
    Data(#[from] DataError),
}

impl From<PasskeyError> for AppError {
    fn from(error: PasskeyError) -> Self {
        match error {
            PasskeyError::NoChallenge | PasskeyError::Refused(_) => {
                tracing::info!(%error, "a passkey was refused");
                Self::Problem(
                    Problem::new(401, "passkey_not_accepted")
                        .detail("The passkey was not accepted. Please try again."),
                )
            }
            PasskeyError::Data(error) => error.into(),
            error => Self::internal(error),
        }
    }
}

/// The question for the browser.
#[derive(Debug, Clone, Serialize, Deserialize, Schema)]
pub struct Challenge {
    /// Send it back with the answer.
    pub ceremony: String,
    /// For `parseCreationOptionsFromJSON` or `parseRequestOptionsFromJSON`.
    pub options: Value,
}

/// What the browser answered.
#[derive(Debug, Clone, Serialize, Deserialize, Schema)]
pub struct Answer {
    /// The one that `begin_registration` or `begin_login` gave.
    pub ceremony: String,
    /// `credential.toJSON()`.
    pub credential: Value,
}

/// A passkey in the list of a user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub struct Passkey {
    /// Finds the passkey again. It is not secret.
    pub id: String,
    /// What the user calls it.
    pub name: String,
    /// Milliseconds since 1970.
    pub created: i64,
    /// When it was last used, in milliseconds since 1970.
    pub used: Option<i64>,
}

/// The passkeys of every user.
pub struct Passkeys<D: Driver = DefaultDriver> {
    database: Db<D>,
    webauthn: Arc<Webauthn>,
    clock: Clock,
    audit: Audit,
}

impl<D: Driver> Clone for Passkeys<D> {
    fn clone(&self) -> Self {
        Self {
            database: self.database.clone(),
            webauthn: Arc::clone(&self.webauthn),
            clock: self.clock.clone(),
            audit: self.audit.clone(),
        }
    }
}

impl<D: Driver> std::fmt::Debug for Passkeys<D> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Passkeys")
            .field("origins", &self.webauthn.get_allowed_origins())
            .finish_non_exhaustive()
    }
}

fn unreadable(error: impl std::error::Error + Send + Sync + 'static) -> PasskeyError {
    PasskeyError::Data(DataError::Other(Box::new(error)))
}

/// The answer of a browser, which can be anything.
fn read<T: DeserializeOwned>(credential: Value) -> Result<T, PasskeyError> {
    serde_json::from_value(credential)
        .map_err(|_| PasskeyError::Refused(WebauthnError::CredentialRetrievalError))
}

fn fingerprint(id: &[u8]) -> String {
    tokens::fingerprint(&URL_SAFE_NO_PAD.encode(id))
}

impl<D: Driver> Passkeys<D> {
    /// Asks the browser to make a passkey for the user that is signed in.
    pub async fn begin_registration(&self, user: &CurrentUser) -> Result<Challenge, PasskeyError> {
        let name = user.name().ok_or(PasskeyError::NoName)?;
        let known = self.credentials(name).await?;
        // A number that says nothing about the user, and is the same for all
        // passkeys of one, so that a device replaces the old one.
        let handle = known
            .first()
            .map_or_else(Uuid::new_v4, |(handle, _)| *handle);
        let ids: Vec<CredentialID> = known
            .iter()
            .map(|(_, passkey)| passkey.cred_id().clone())
            .collect();
        let (question, state) = self
            .webauthn
            .start_passkey_registration(handle, name, name, Some(ids))
            .map_err(PasskeyError::Refused)?;
        let mut options = serde_json::to_value(question.public_key).map_err(unreadable)?;
        // The login does not ask for a name, so the device must keep it.
        options["authenticatorSelection"]["residentKey"] = "required".into();
        options["authenticatorSelection"]["requireResidentKey"] = true.into();
        self.keep(Some(name), &(handle, state), options).await
    }

    /// Keeps the passkey that the browser made. `name` is for the list.
    pub async fn finish_registration(
        &self,
        user: &CurrentUser,
        name: &str,
        answer: Answer,
    ) -> Result<Passkey, PasskeyError> {
        let user = user.name().ok_or(PasskeyError::NoName)?;
        let (owner, state) = self.take(&answer.ceremony).await?;
        if owner.as_deref() != Some(user) {
            return Err(PasskeyError::NoChallenge);
        }
        let (handle, state): (Uuid, PasskeyRegistration) =
            serde_json::from_str(&state).map_err(|_| PasskeyError::NoChallenge)?;
        let answer: RegisterPublicKeyCredential = read(answer.credential)?;
        let passkey = self
            .webauthn
            .finish_passkey_registration(&answer, &state)
            .map_err(PasskeyError::Refused)?;
        let kept = Passkey {
            id: fingerprint(passkey.cred_id()),
            name: name.chars().take(200).collect(),
            created: self.clock.unix_millis(),
            used: None,
        };
        self.database
            .statement(
                "insert into scafra_passkeys \
                 (id, user_name, user_handle, name, credential, created) \
                 values (?, ?, ?, ?, ?, ?)",
            )
            .bind(&*kept.id)
            .bind(user)
            .bind(handle.to_string())
            .bind(&*kept.name)
            .bind(serde_json::to_string(&passkey).map_err(unreadable)?)
            .bind(kept.created)
            .execute()
            .await?;
        self.record("passkey_added", user, &kept.id).await;
        Ok(kept)
    }

    /// Asks the browser for any passkey of this application.
    pub async fn begin_login(&self) -> Result<Challenge, PasskeyError> {
        let (question, state) = self
            .webauthn
            .start_discoverable_authentication()
            .map_err(PasskeyError::Refused)?;
        let options = serde_json::to_value(question.public_key).map_err(unreadable)?;
        self.keep(None, &state, options).await
    }

    /// The name of the user whose passkey answered.
    pub async fn finish_login(&self, answer: Answer) -> Result<String, PasskeyError> {
        let result = self.check_login(answer).await;
        if let Err(error @ (PasskeyError::Refused(_) | PasskeyError::NoChallenge)) = &result {
            let event = AuditEvent::new("login_failed");
            self.audit
                .record(event.detail(format!("passkey: {error}")))
                .await;
        }
        result
    }

    async fn check_login(&self, answer: Answer) -> Result<String, PasskeyError> {
        let (_, state) = self.take(&answer.ceremony).await?;
        let state: DiscoverableAuthentication =
            serde_json::from_str(&state).map_err(|_| PasskeyError::NoChallenge)?;
        let answer: PublicKeyCredential = read(answer.credential)?;
        let (handle, id) = self
            .webauthn
            .identify_discoverable_authentication(&answer)
            .map_err(PasskeyError::Refused)?;
        let id = fingerprint(id);
        let row = self
            .database
            .statement(
                "select user_name, credential from scafra_passkeys \
                 where id = ? and user_handle = ?",
            )
            .bind(&*id)
            .bind(handle.to_string())
            .fetch_optional()
            .await?
            .ok_or(PasskeyError::Refused(WebauthnError::CredentialNotFound))?;
        let user = row.text("user_name")?;
        let mut passkey: webauthn_rs::prelude::Passkey =
            serde_json::from_str(&row.text("credential")?).map_err(unreadable)?;
        // It also refuses a counter that went back, which a copy would have.
        let result = self
            .webauthn
            .finish_discoverable_authentication_v2(&answer, state, &passkey)
            .map_err(PasskeyError::Refused)?;
        passkey.update_credential(&result);
        self.database
            .statement("update scafra_passkeys set credential = ?, used = ? where id = ?")
            .bind(serde_json::to_string(&passkey).map_err(unreadable)?)
            .bind(self.clock.unix_millis())
            .bind(id)
            .execute()
            .await?;
        Ok(user)
    }

    /// The passkeys of a user, the newest first.
    pub async fn of(&self, user: &str) -> Result<Vec<Passkey>, PasskeyError> {
        let rows = self
            .database
            .statement(
                "select id, name, created, used from scafra_passkeys \
                 where user_name = ? order by created desc, id",
            )
            .bind(user)
            .fetch_all()
            .await?;
        rows.iter()
            .map(|row| {
                Ok(Passkey {
                    id: row.text("id")?,
                    name: row.text("name")?,
                    created: row.integer("created")?,
                    used: row.optional_integer("used")?,
                })
            })
            .collect()
    }

    /// Removes a passkey of the user.
    pub async fn remove(&self, user: &str, id: &str) -> Result<(), PasskeyError> {
        let removed = self
            .database
            .statement("delete from scafra_passkeys where id = ? and user_name = ?")
            .bind(id)
            .bind(user)
            .execute()
            .await?;
        if removed == 0 {
            return Err(DataError::NotFound.into());
        }
        self.record("passkey_removed", user, id).await;
        Ok(())
    }

    async fn credentials(
        &self,
        user: &str,
    ) -> Result<Vec<(Uuid, webauthn_rs::prelude::Passkey)>, PasskeyError> {
        let rows = self
            .database
            .statement("select user_handle, credential from scafra_passkeys where user_name = ?")
            .bind(user)
            .fetch_all()
            .await?;
        rows.iter()
            .map(|row| {
                let handle = row.text("user_handle")?.parse().map_err(unreadable)?;
                let passkey = serde_json::from_str(&row.text("credential")?).map_err(unreadable)?;
                Ok((handle, passkey))
            })
            .collect()
    }

    async fn keep(
        &self,
        user: Option<&str>,
        state: &impl Serialize,
        options: Value,
    ) -> Result<Challenge, PasskeyError> {
        let ceremony = tokens::generate().map_err(unreadable)?;
        let now = self.clock.unix_millis();
        self.database
            .statement("delete from scafra_passkey_challenges where expires <= ?")
            .bind(now)
            .execute()
            .await?;
        self.database
            .statement(
                "insert into scafra_passkey_challenges (id, user_name, state, expires) \
                 values (?, ?, ?, ?)",
            )
            .bind(tokens::fingerprint(&ceremony))
            .bind(user)
            .bind(serde_json::to_string(state).map_err(unreadable)?)
            .bind(now.saturating_add(PATIENCE.as_millis() as i64))
            .execute()
            .await?;
        Ok(Challenge { ceremony, options })
    }

    /// A question has one answer.
    async fn take(&self, ceremony: &str) -> Result<(Option<String>, String), PasskeyError> {
        let id = tokens::fingerprint(ceremony);
        let row = self
            .database
            .statement(
                "select user_name, state from scafra_passkey_challenges \
                 where id = ? and expires > ?",
            )
            .bind(&*id)
            .bind(self.clock.unix_millis())
            .fetch_optional()
            .await?
            .ok_or(PasskeyError::NoChallenge)?;
        let removed = self
            .database
            .statement("delete from scafra_passkey_challenges where id = ?")
            .bind(id)
            .execute()
            .await?;
        if removed != 1 {
            return Err(PasskeyError::NoChallenge);
        }
        Ok((row.optional_text("user_name")?, row.text("state")?))
    }

    async fn record(&self, kind: &'static str, user: &str, id: &str) {
        let event = AuditEvent::new(kind).user_name(user).target(user);
        self.audit.record(event.detail(id)).await;
    }
}

fn webauthn(settings: &PasskeySettings, production: bool) -> Result<Webauthn, PasskeyError> {
    let wrong = |text: &str| PasskeyError::Settings(text.to_owned());
    let local = settings.domain.is_empty();
    if local && production {
        return Err(wrong("there is no domain"));
    }
    let domain = if local { "localhost" } else { &settings.domain };
    let origins = if settings.origins.is_empty() {
        let scheme = if local { "http" } else { "https" };
        vec![format!("{scheme}://{domain}")]
    } else {
        settings.origins.clone()
    };
    let origins: Vec<Url> = origins
        .iter()
        .map(|origin| Url::parse(origin).map_err(|error| wrong(&format!("`{origin}`: {error}"))))
        .collect::<Result<_, _>>()?;
    let Some((first, others)) = origins.split_first() else {
        return Err(wrong("there is no origin"));
    };
    let name = if settings.name.is_empty() {
        domain
    } else {
        &settings.name
    };
    let mut builder = WebauthnBuilder::new(domain, first)
        .map_err(|error| wrong(&error.to_string()))?
        .rp_name(name)
        .timeout(PATIENCE)
        .allow_any_port(local);
    for origin in others {
        builder = builder.append_allowed_origin(origin);
    }
    builder.build().map_err(|error| wrong(&error.to_string()))
}

/// Used unless the application provides its own.
#[provides(default)]
pub async fn passkeys(
    settings: Settings<PasskeySettings>,
    database: Db,
    clock: Clock,
    audit: Audit,
    extension: Extension,
) -> Result<Passkeys, PasskeyError> {
    let webauthn = webauthn(&settings, extension.is_production())?;
    extension.table(&database, "scafra_passkeys", TABLE).await?;
    extension
        .table(&database, "scafra_passkey_challenges", CHALLENGES)
        .await?;
    Ok(Passkeys {
        database,
        webauthn: Arc::new(webauthn),
        clock,
        audit,
    })
}

impl<D: Driver> AsyncResource for Passkeys<D> {
    type ShutdownError = std::convert::Infallible;

    async fn shutdown(
        &self,
        _reason: ShutdownReason,
        _policy: ShutdownPolicy,
    ) -> Result<(), Self::ShutdownError> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn production_needs_a_domain_and_addresses_on_it() {
        let empty = PasskeySettings::default();
        assert!(webauthn(&empty, false).is_ok());
        assert!(webauthn(&empty, true).is_err());
        let set = |origins: &[&str]| PasskeySettings {
            domain: "example.com".to_owned(),
            origins: origins.iter().map(|&origin| origin.to_owned()).collect(),
            ..Default::default()
        };
        assert!(webauthn(&set(&[]), true).is_ok());
        assert!(webauthn(&set(&["https://shop.example.com"]), true).is_ok());
        assert!(webauthn(&set(&["https://example.org"]), true).is_err());
        assert!(webauthn(&set(&["https://badexample.com"]), true).is_err());
    }
}
