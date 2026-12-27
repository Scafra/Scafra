//! Login with the password of a company account: Active Directory, OpenLDAP and
//! every other directory with LDAP.
//!
//! ```yaml
//! security:
//!   enabled: true
//!   session:
//!     enabled: true
//!     login_path: /login/ldap
//! ldap:
//!   kind: active_directory
//!   urls: [ldaps://dc1.example.com, ldaps://dc2.example.com]
//!   base: dc=example,dc=com
//!   bind_dn: cn=shop,ou=services,dc=example,dc=com
//!   # bind_password: SCAFRA_LDAP_BIND_PASSWORD
//!   roles:
//!     admin: [Shop administrators]
//!     clerk: [Shop staff, Warehouse]
//! ```
//!
//! That is all: `/login/ldap` has a page that asks for the name and the
//! password. With `ldap.page: false` the application has its own page, and
//! calls [`Ldap::login`]:
//!
//! ```ignore
//! #[post("/login")]
//! #[public]
//! #[limits(rate = "10/1m")]
//! async fn login(ldap: Ldap, session: Session, form: Submitted<Login>) -> Result<Response> {
//!     match ldap.login(&form.name, &form.password).await? {
//!         Some(user) => session.login(user)?,
//!         None => return Ok(View(LoginPage::wrong()).invalid()),
//!     }
//!     Ok(Redirect::to("/").into_response())
//! }
//! ```
//!
//! # How it works
//!
//! 1. The application signs in at the directory with `ldap.bind_dn`, and finds
//!    the one entry that has the name of the user.
//! 2. It signs in again as that entry, with the password of the user. The
//!    directory decides, so locked and expired accounts stay out.
//! 3. It reads the groups. In Active Directory, groups inside groups count too.
//!    `ldap.roles` says which group gives which role, and other groups give
//!    nothing.
//!
//! The password is neither kept nor written to the log. A connection without
//! encryption is refused, unless it goes to this computer. An empty password is
//! refused here, because many directories accept it as a login without a name.
//!
//! Without `ldap.urls`, OpenLDAP is started in a container for development and
//! tests, with the users in `ldap.dev_users`. The password is `password`.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod dev;
pub mod directory;
pub mod routes;

pub use dev::DEV_PASSWORD;
pub use directory::{Ldap, LdapError};

use std::collections::BTreeMap;

use scafra::prelude::*;
use serde::{Deserialize, Serialize};

/// What a directory calls things.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum DirectoryKind {
    /// Active Directory, and Samba as a domain controller. People sign in with
    /// `ada` or `ada@example.com`.
    ActiveDirectory,
    /// OpenLDAP, 389 Directory Server and others. People sign in with `uid`.
    #[default]
    Standard,
}

/// The section `ldap` of the configuration.
#[derive(Debug, Clone, Serialize, Deserialize, Config)]
#[config(prefix = "ldap")]
#[serde(default, deny_unknown_fields)]
pub struct LdapSettings {
    /// `active_directory` or `standard`. It chooses what `user_filter`,
    /// `group_filter` and `name_attribute` are when they are not set.
    pub kind: DirectoryKind,
    /// The servers, such as `ldaps://dc1.example.com`. The next one is asked
    /// when one does not answer.
    pub urls: Vec<String>,
    /// Encrypts a connection to `ldap://` before anything is sent.
    pub start_tls: bool,
    /// A file with the certificates that the servers are checked with, instead
    /// of those of the system.
    pub ca_file: Option<String>,
    /// Who the application signs in as to find people. It needs to read only.
    pub bind_dn: String,
    /// The password of `bind_dn`.
    pub bind_password: Option<Secret>,
    /// Where people and groups are, such as `dc=example,dc=com`.
    pub base: String,
    /// Where groups are, when that is somewhere else.
    pub group_base: Option<String>,
    /// Finds a person. `{name}` is what the person wrote.
    pub user_filter: Option<String>,
    /// Finds the groups of a person. `{dn}` is the entry of the person, and
    /// `{name}` the value of `name_attribute`.
    pub group_filter: Option<String>,
    /// What the user is called in the application: `sAMAccountName` or `uid`.
    pub name_attribute: Option<String>,
    /// More attributes for your own [`LdapUsers`].
    pub attributes: Vec<String>,
    /// The groups that give each role, by the name of the group or by its whole
    /// address in the directory. Capital letters make no difference.
    pub roles: BTreeMap<String, Vec<String>>,
    /// Whether `/login/ldap` has a page.
    pub page: bool,
    /// Where a user goes after the login.
    pub after_login: String,
    /// How long to wait for a server.
    pub timeout_ms: u64,
    /// Users and their groups in the OpenLDAP that is started for development
    /// and tests, when `urls` is not set. The password is `password`.
    pub dev_users: BTreeMap<String, Vec<String>>,
}

impl Default for LdapSettings {
    fn default() -> Self {
        Self {
            kind: DirectoryKind::default(),
            urls: Vec::new(),
            start_tls: false,
            ca_file: None,
            bind_dn: String::new(),
            bind_password: None,
            base: String::new(),
            group_base: None,
            user_filter: None,
            group_filter: None,
            name_attribute: None,
            attributes: Vec::new(),
            roles: BTreeMap::new(),
            page: true,
            after_login: "/".to_owned(),
            timeout_ms: 5_000,
            dev_users: BTreeMap::from([
                ("admin".to_owned(), vec!["admin".to_owned()]),
                ("user".to_owned(), Vec::new()),
            ]),
        }
    }
}

/// Somebody whose password the directory has accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct LdapPerson {
    /// The address of the entry.
    pub dn: String,
    /// The value of `ldap.name_attribute`.
    pub name: String,
    /// The addresses of the groups.
    pub groups: Vec<String>,
    /// From `ldap.roles`.
    pub roles: Vec<String>,
    /// Those that `ldap.attributes` asks for, by their names in small letters.
    pub attributes: BTreeMap<String, Vec<String>>,
}

impl LdapPerson {
    /// The first value of an attribute, such as `mail`.
    pub fn attribute(&self, name: &str) -> Option<&str> {
        let values = self.attributes.get(&name.to_ascii_lowercase())?;
        values.first().map(String::as_str)
    }
}

/// Turns an entry of the directory into a user of the application.
///
/// Provide `Arc<dyn LdapUsers>` to look the user up, or to refuse one with
/// `None`. Otherwise the user has the name and the roles of [`LdapPerson`].
#[async_trait::async_trait]
pub trait LdapUsers: Send + Sync {
    /// The user of this application. `None` refuses the login.
    async fn recognise(
        &self,
        person: &LdapPerson,
    ) -> Result<Option<CurrentUser>, Box<dyn std::error::Error + Send + Sync>>;
}

struct AsTheyAre;

#[async_trait::async_trait]
impl LdapUsers for AsTheyAre {
    async fn recognise(
        &self,
        person: &LdapPerson,
    ) -> Result<Option<CurrentUser>, Box<dyn std::error::Error + Send + Sync>> {
        let user = CurrentUser::new(&person.name).with_roles(person.roles.clone());
        Ok(Some(user))
    }
}

/// Used unless the application provides its own [`LdapUsers`].
#[provides(default)]
pub fn users_from_directory() -> Arc<dyn LdapUsers> {
    Arc::new(AsTheyAre)
}

scafra::module!();
