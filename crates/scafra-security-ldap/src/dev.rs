//! OpenLDAP in a container, for development and tests.

use std::{collections::HashSet, sync::Arc, time::Duration};

use ldap3::dn_escape;
use scafra::{
    extension::{Container, Extension},
    Secret,
};

use crate::{directory::connect, LdapError, LdapSettings};

/// The password of everybody in `ldap.dev_users`.
pub const DEV_PASSWORD: &str = "password";

const BASE: &str = "dc=example,dc=com";
const ADMIN: &str = "cn=admin,dc=example,dc=com";
const PATIENCE: usize = 120;
/// The entry is there already.
const EXISTS: u32 = 68;

fn failed(error: impl std::fmt::Display) -> LdapError {
    LdapError::Directory(format!("OpenLDAP for development: {error}"))
}

/// Starts OpenLDAP, and makes the users and groups in the settings. Answers with
/// the settings for it.
pub(crate) async fn start(
    settings: &LdapSettings,
    extension: &Extension,
) -> Result<LdapSettings, LdapError> {
    let service = extension
        .dev_service(|| {
            Container::new("openldap", "osixia/openldap:1.5.0", 389)
                .environment("LDAP_DOMAIN", "example.com")
                .environment("LDAP_ADMIN_PASSWORD", "admin")
        })
        .await
        .map_err(failed)?
        .ok_or_else(|| LdapError::Settings("set `ldap.urls`".to_owned()))?;
    // Other users have a place of their own, so a change is seen at the next
    // start, and tests do not disturb each other.
    let place = place(settings, extension.application());
    let base = format!("ou={place},{BASE}");
    let settings = LdapSettings {
        kind: crate::DirectoryKind::Standard,
        urls: vec![format!("ldap://127.0.0.1:{}", service.port())],
        bind_dn: ADMIN.to_owned(),
        bind_password: Some(Secret::from("admin".to_owned())),
        base: base.clone(),
        ..settings.clone()
    };
    let tls = Arc::new(crate::directory::no_tls()?);
    let mut left = PATIENCE;
    let mut ldap = loop {
        if let Ok(mut ldap) = connect(&settings, &settings.urls[0], &tls).await {
            let bound = ldap.simple_bind(ADMIN, "admin").await;
            if bound.is_ok_and(|bound| bound.rc == 0) {
                break ldap;
            }
        }
        left -= 1;
        if left == 0 {
            return Err(failed("it does not start"));
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    };
    let mut entries = vec![(
        base.clone(),
        vec![("objectClass", vec!["organizationalUnit".to_owned()])],
    )];
    let person = |name: &str| format!("uid={},{base}", dn_escape(name));
    for name in settings.dev_users.keys() {
        entries.push((
            person(name),
            vec![
                ("objectClass", vec!["inetOrgPerson".to_owned()]),
                ("cn", vec![name.clone()]),
                ("sn", vec!["Example".to_owned()]),
                ("mail", vec![format!("{name}@example.com")]),
                ("userPassword", vec![DEV_PASSWORD.to_owned()]),
            ],
        ));
    }
    let groups = settings.dev_users.values().flatten();
    for group in groups.collect::<std::collections::BTreeSet<_>>() {
        let members = settings.dev_users.iter();
        let members = members.filter(|(_, groups)| groups.contains(group));
        entries.push((
            format!("cn={},{base}", dn_escape(group.as_str())),
            vec![
                ("objectClass", vec!["groupOfNames".to_owned()]),
                ("member", members.map(|(name, _)| person(name)).collect()),
            ],
        ));
    }
    for (dn, attributes) in entries {
        let attributes = attributes
            .into_iter()
            .map(|(name, values)| (name.to_owned(), values.into_iter().collect::<HashSet<_>>()));
        let made = ldap.add(&dn, attributes.collect()).await.map_err(failed)?;
        // An earlier start made it, or another test at the same time.
        if !matches!(made.rc, 0 | EXISTS) {
            return Err(failed(made));
        }
    }
    let _ = ldap.unbind().await;
    if !extension.is_test() {
        let users = settings.dev_users.keys().cloned().collect::<Vec<_>>();
        tracing::info!(
            users = %users.join(", "),
            password = DEV_PASSWORD,
            "OpenLDAP for development is ready"
        );
    }
    Ok(settings)
}

fn place(settings: &LdapSettings, application: &str) -> String {
    use std::hash::BuildHasher;
    let hasher = std::hash::BuildHasherDefault::<std::hash::DefaultHasher>::default();
    let hash = hasher.hash_one(&settings.dev_users);
    format!("{application}-{:08x}", hash >> 32)
}
