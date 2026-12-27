//! What is asked of the directory.

use std::{collections::BTreeMap, time::Duration};

use ldap3::{ldap_escape, LdapConnAsync, LdapConnSettings, Scope, SearchEntry};
use rustls::{pki_types::pem::PemObject, pki_types::CertificateDer, ClientConfig, RootCertStore};
use scafra::{extension::Extension, prelude::*};
use tokio::sync::OnceCell;

use crate::{DirectoryKind, LdapPerson, LdapSettings, LdapUsers};

/// The directory. Inject it for a login page of your own.
#[derive(Clone)]
pub struct Ldap(Arc<State>);

struct State {
    settings: LdapSettings,
    users: Arc<dyn LdapUsers>,
    audit: Audit,
    tls: Arc<ClientConfig>,
    extension: Extension,
    /// The settings for the OpenLDAP for development.
    started: OnceCell<LdapSettings>,
}

impl std::fmt::Debug for Ldap {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Ldap")
            .field("urls", &self.0.settings.urls)
            .finish_non_exhaustive()
    }
}

/// Why nobody could be asked. A wrong password is no error.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum LdapError {
    /// The section `ldap` of the configuration is not valid.
    #[error("{0}")]
    Settings(String),
    /// No server answered, or not as expected.
    #[error("the directory could not be used: {0}")]
    Directory(String),
    /// [`LdapUsers`] failed.
    #[error("the user could not be recognised: {0}")]
    Users(#[source] Box<dyn std::error::Error + Send + Sync>),
}

impl From<LdapError> for AppError {
    fn from(error: LdapError) -> Self {
        match error {
            LdapError::Directory(reason) => {
                tracing::error!(%reason, "the directory of users does not work");
                Self::Problem(
                    Problem::new(502, "login_unavailable")
                        .detail("The login does not work right now. Please try again later."),
                )
            }
            error => Self::internal(error),
        }
    }
}

fn directory(error: impl std::fmt::Display) -> LdapError {
    LdapError::Directory(error.to_string())
}

/// The answer of a directory to a wrong name or password.
const INVALID_CREDENTIALS: u32 = 49;
/// OpenLDAP says this when the entry may not sign in.
const UNWILLING: u32 = 53;
/// Longer than any name in a directory.
const LONGEST: usize = 256;

impl Ldap {
    /// The user with this name and password. `None` when the directory refuses
    /// them, or when [`LdapUsers`] does.
    ///
    /// Put `#[limits(rate = "10/1m")]` on the route that calls it, so that
    /// nobody can guess passwords or have accounts locked.
    pub async fn login(
        &self,
        name: &str,
        password: &str,
    ) -> Result<Option<CurrentUser>, LdapError> {
        let person = self.check(name, password).await?;
        let user = match &person {
            Some(person) => {
                let user = self.0.users.recognise(person).await;
                user.map_err(LdapError::Users)?
            }
            None => None,
        };
        if user.is_none() {
            let name = name.chars().take(200).collect::<String>();
            self.0
                .audit
                .record(AuditEvent::new("login_failed").user_name(name))
                .await;
        }
        Ok(user)
    }

    /// The entry of a person, when the password is right.
    pub async fn check(&self, name: &str, password: &str) -> Result<Option<LdapPerson>, LdapError> {
        // A bind without a password is a login as nobody, which succeeds.
        if name.is_empty() || password.is_empty() || name.len() > LONGEST || name.contains('\0') {
            return Ok(None);
        }
        let settings = self.settings().await?;
        let mut last = None;
        for url in &settings.urls {
            let asked = self.ask(settings, url, name, password);
            let limit = Duration::from_millis(settings.timeout_ms).saturating_mul(4);
            match tokio::time::timeout(limit, asked).await {
                Ok(Err(LdapError::Directory(error))) => {
                    tracing::warn!(url, %error, "a server of the directory does not answer");
                    last = Some(error);
                }
                Ok(answer) => return answer,
                Err(_) => last = Some("it took too long".to_owned()),
            }
        }
        Err(LdapError::Directory(
            last.unwrap_or_else(|| "there is no server".to_owned()),
        ))
    }

    async fn settings(&self) -> Result<&LdapSettings, LdapError> {
        let State {
            settings,
            extension,
            started,
            ..
        } = &*self.0;
        if !settings.urls.is_empty() {
            return Ok(settings);
        }
        started
            .get_or_try_init(|| crate::dev::start(settings, extension))
            .await
    }

    async fn ask(
        &self,
        settings: &LdapSettings,
        url: &str,
        name: &str,
        password: &str,
    ) -> Result<Option<LdapPerson>, LdapError> {
        let timeout = Duration::from_millis(settings.timeout_ms);
        let mut ldap = connect(settings, url, &self.0.tls).await?;
        if !settings.bind_dn.is_empty() {
            let secret = settings.bind_password.as_ref();
            let secret = secret.map_or("", |secret| secret.expose().as_str());
            let bound = ldap
                .with_timeout(timeout)
                .simple_bind(&settings.bind_dn, secret);
            let bound = bound.await.map_err(directory)?;
            if bound.rc != 0 {
                return Err(LdapError::Settings(format!(
                    "the directory does not accept `ldap.bind_dn` with `ldap.bind_password`: {bound}"
                )));
            }
        }
        let words = Words::of(settings);
        let mut wanted = settings.attributes.clone();
        wanted.push(words.name_attribute.to_owned());
        let filter = words.user_filter.replace("{name}", &ldap_escape(name));
        let found = search(&mut ldap, timeout, &settings.base, &filter, &wanted).await?;
        let [entry] = found.as_slice() else {
            if found.len() > 1 {
                tracing::error!("`ldap.user_filter` finds several entries for one name, so nobody can sign in with it");
            }
            return Ok(None);
        };
        // On a connection of its own, so that the search for the groups is
        // still that of the application.
        let mut other = connect(settings, url, &self.0.tls).await?;
        let bound = other.with_timeout(timeout).simple_bind(&entry.dn, password);
        let bound = bound.await.map_err(directory)?;
        let _ = other.unbind().await;
        match bound.rc {
            0 => {}
            INVALID_CREDENTIALS | UNWILLING => return Ok(None),
            _ => return Err(directory(bound)),
        }

        let attributes = entry.attrs.iter();
        let attributes = attributes
            .map(|(name, values)| (name.to_ascii_lowercase(), values.clone()))
            .collect::<BTreeMap<_, _>>();
        let own = attributes.get(&words.name_attribute.to_ascii_lowercase());
        let own = own.and_then(|values| values.first()).ok_or_else(|| {
            LdapError::Settings(format!(
                "the entry of a user has no attribute `{}`; set `ldap.name_attribute`",
                words.name_attribute
            ))
        })?;
        let filter = words
            .group_filter
            .replace("{dn}", &ldap_escape(entry.dn.as_str()))
            .replace("{name}", &ldap_escape(own.as_str()));
        let base = settings.group_base.as_ref().unwrap_or(&settings.base);
        let groups = search(&mut ldap, timeout, base, &filter, &["cn".to_owned()]).await?;
        let _ = ldap.unbind().await;

        let mut person = LdapPerson {
            dn: entry.dn.clone(),
            name: own.clone(),
            groups: Vec::new(),
            roles: Vec::new(),
            attributes,
        };
        let mut names = Vec::new();
        for group in groups {
            names.push(group.dn.to_lowercase());
            let common = group.attrs.iter();
            let common = common.filter(|(name, _)| name.eq_ignore_ascii_case("cn"));
            names.extend(
                common
                    .flat_map(|(_, values)| values)
                    .map(|name| name.to_lowercase()),
            );
            person.groups.push(group.dn);
        }
        for (role, groups) in &settings.roles {
            if groups
                .iter()
                .any(|group| names.contains(&group.to_lowercase()))
            {
                person.roles.push(role.clone());
            }
        }
        Ok(Some(person))
    }

    pub(crate) fn has_page(&self) -> bool {
        self.0.settings.page
    }

    pub(crate) fn after_login(&self) -> &str {
        &self.0.settings.after_login
    }
}

/// What the kind of the directory decides, unless the settings do.
struct Words<'a> {
    user_filter: &'a str,
    group_filter: &'a str,
    name_attribute: &'a str,
}

impl<'a> Words<'a> {
    fn of(settings: &'a LdapSettings) -> Self {
        let (user, group, name) = match settings.kind {
            DirectoryKind::ActiveDirectory => (
                "(&(objectCategory=person)(objectClass=user)\
                 (|(sAMAccountName={name})(userPrincipalName={name})))",
                // The rule follows groups inside groups.
                "(&(objectClass=group)(member:1.2.840.113556.1.4.1941:={dn}))",
                "sAMAccountName",
            ),
            DirectoryKind::Standard => (
                "(&(objectClass=person)(uid={name}))",
                "(|(member={dn})(uniqueMember={dn})(memberUid={name}))",
                "uid",
            ),
        };
        Self {
            user_filter: settings.user_filter.as_deref().unwrap_or(user),
            group_filter: settings.group_filter.as_deref().unwrap_or(group),
            name_attribute: settings.name_attribute.as_deref().unwrap_or(name),
        }
    }
}

pub(crate) async fn connect(
    settings: &LdapSettings,
    url: &str,
    tls: &Arc<ClientConfig>,
) -> Result<ldap3::Ldap, LdapError> {
    let options = LdapConnSettings::new()
        .set_conn_timeout(Duration::from_millis(settings.timeout_ms))
        .set_starttls(settings.start_tls && url.starts_with("ldap:"))
        .set_config(Arc::clone(tls));
    let connected = LdapConnAsync::with_settings(options, url).await;
    let (connection, ldap) = connected.map_err(directory)?;
    tokio::spawn(async move {
        if let Err(error) = connection.drive().await {
            tracing::debug!(%error, "a connection to the directory ended");
        }
    });
    Ok(ldap)
}

async fn search(
    ldap: &mut ldap3::Ldap,
    timeout: Duration,
    base: &str,
    filter: &str,
    attributes: &[String],
) -> Result<Vec<SearchEntry>, LdapError> {
    let found = ldap
        .with_timeout(timeout)
        .search(base, Scope::Subtree, filter, attributes)
        .await;
    let (entries, _) = found
        .and_then(ldap3::SearchResult::success)
        .map_err(directory)?;
    // Active Directory adds the addresses of other domains.
    let entries = entries.into_iter().filter(|entry| !entry.is_ref());
    Ok(entries.map(SearchEntry::construct).collect())
}

/// Passwords go over the connection, so it must be encrypted or stay here.
fn is_safe(url: &str, start_tls: bool) -> bool {
    if url.starts_with("ldaps://") {
        return true;
    }
    let Some(rest) = url.strip_prefix("ldap://") else {
        return false;
    };
    let host = rest.split('/').next().unwrap_or_default();
    let host = match host.strip_prefix('[') {
        Some(host) => host.split(']').next().unwrap_or_default(),
        None => host.split(':').next().unwrap_or_default(),
    };
    let is_here = host == "localhost"
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|address| address.is_loopback());
    start_tls || is_here
}

fn trust(ca_file: Option<&str>) -> Result<ClientConfig, LdapError> {
    let mut roots = RootCertStore::empty();
    if let Some(path) = ca_file {
        let wrong = |error: &dyn std::fmt::Display| {
            LdapError::Settings(format!("ldap.ca_file: `{path}` cannot be used: {error}"))
        };
        for certificate in CertificateDer::pem_file_iter(path).map_err(|error| wrong(&error))? {
            let certificate = certificate.map_err(|error| wrong(&error))?;
            roots.add(certificate).map_err(|error| wrong(&error))?;
        }
        if roots.is_empty() {
            return Err(wrong(&"it has no certificate"));
        }
    } else {
        let (_, ignored) =
            roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
        if ignored > 0 {
            tracing::debug!(ignored, "certificates of the system cannot be read");
        }
    }
    configured(roots)
}

#[expect(
    deprecated,
    reason = "the other clients of Scafra use ring, and must move at the same time"
)]
fn configured(roots: RootCertStore) -> Result<ClientConfig, LdapError> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|error| LdapError::Settings(error.to_string()))?;
    Ok(config.with_root_certificates(roots).with_no_client_auth())
}

/// For the directory for development, which is on this computer.
pub(crate) fn no_tls() -> Result<ClientConfig, LdapError> {
    configured(RootCertStore::empty())
}

/// Makes the [`Ldap`] of the configuration.
#[provides(default)]
pub fn ldap(
    settings: Settings<LdapSettings>,
    users: Arc<dyn LdapUsers>,
    audit: Audit,
    extension: Extension,
) -> Result<Ldap, LdapError> {
    let missing = |text: &str| Err(LdapError::Settings(text.to_owned()));
    if settings.urls.is_empty() {
        if extension.is_production() {
            return missing("set `ldap.urls`, such as [ldaps://dc1.example.com]");
        }
    } else {
        if settings.base.is_empty() {
            return missing("set `ldap.base`, such as dc=example,dc=com");
        }
        for url in &settings.urls {
            if !is_safe(url, settings.start_tls) {
                return Err(LdapError::Settings(format!(
                    "ldap.urls: `{url}` would send passwords without encryption; use ldaps://, or set `ldap.start_tls: true`"
                )));
            }
        }
        if !settings.bind_dn.is_empty() && settings.bind_password.is_none() {
            return missing("set `ldap.bind_password`, with SCAFRA_LDAP_BIND_PASSWORD");
        }
    }
    let words = Words::of(&settings);
    if !words.user_filter.contains("{name}") {
        return missing("ldap.user_filter: write `{name}` where the name of the person goes");
    }
    let config = extension.config();
    let config = config.map_err(|error| LdapError::Settings(error.to_string()))?;
    if settings.page && !config.security.session.enabled {
        return missing("set `security.session.enabled: true`, because the login is kept there, or `ldap.page: false`");
    }
    Ok(Ldap(Arc::new(State {
        tls: Arc::new(trust(settings.ca_file.as_deref())?),
        settings: (*settings).clone(),
        users,
        audit,
        extension,
        started: OnceCell::new(),
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passwords_leave_the_computer_with_encryption_only() {
        for (url, start_tls, safe) in [
            ("ldaps://dc.example.com", false, true),
            ("ldap://dc.example.com", false, false),
            ("ldap://dc.example.com", true, true),
            ("ldap://127.0.0.1:389", false, true),
            ("ldap://[::1]:389", false, true),
            ("ldap://localhost.example.com", false, false),
            ("ldapi:///var/run/ldap", false, false),
            ("http://127.0.0.1", true, false),
        ] {
            assert_eq!(is_safe(url, start_tls), safe, "{url} {start_tls}");
        }
    }

    #[test]
    fn a_name_cannot_change_the_filter() {
        let settings = LdapSettings::default();
        let words = Words::of(&settings);
        let filter = words
            .user_filter
            .replace("{name}", &ldap_escape("*)(uid=admin"));
        assert_eq!(filter, "(&(objectClass=person)(uid=\\2a\\29\\28uid=admin))");
    }
}
