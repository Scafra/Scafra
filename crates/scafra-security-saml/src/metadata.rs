//! What the identity provider says about itself, and what this application does.

use std::fmt::Write as _;

use chrono::{DateTime, Utc};
use roxmltree::Node;

use crate::xml::{children, decode, parse, text, Key, Refused};

/// Of metadata.
const METADATA: &str = "urn:oasis:names:tc:SAML:2.0:metadata";
const DSIG: &str = "http://www.w3.org/2000/09/xmldsig#";
const REDIRECT: &str = "urn:oasis:names:tc:SAML:2.0:bindings:HTTP-Redirect";

/// The provider that people sign in at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct IdentityProvider {
    /// Its name, which is an address in most cases.
    pub(crate) issuer: String,
    /// Where the browser is sent.
    pub(crate) login: String,
    pub(crate) keys: Vec<Key>,
}

/// Reads metadata. `issuer` chooses one when there are several.
pub(crate) fn read(
    metadata: &str,
    issuer: Option<&str>,
    now: DateTime<Utc>,
) -> Result<IdentityProvider, Refused> {
    let document = parse(metadata.trim_start_matches('\u{feff}'))?;
    let providers = document
        .descendants()
        .filter(|node| node.has_tag_name((METADATA, "EntityDescriptor")))
        .filter(|node| {
            children(*node, METADATA, "IDPSSODescriptor")
                .next()
                .is_some()
        })
        .filter(|node| issuer.is_none() || node.attribute("entityID") == issuer)
        .collect::<Vec<_>>();
    let provider = match providers.as_slice() {
        [provider] => *provider,
        [] => return Err("the metadata has no identity provider with this name".into()),
        _ => return Err("the metadata has several identity providers; set `saml.issuer`".into()),
    };
    let ended = |node: &Node<'_, '_>| {
        let until = node.attribute("validUntil");
        until.is_some_and(|until| !time(until).is_some_and(|until| until > now))
    };
    if provider.ancestors().any(|node| ended(&node)) {
        return Err("the metadata is no longer valid".into());
    }

    let mut found = IdentityProvider {
        issuer: provider
            .attribute("entityID")
            .unwrap_or_default()
            .to_owned(),
        login: String::new(),
        keys: Vec::new(),
    };
    for role in children(provider, METADATA, "IDPSSODescriptor") {
        for service in children(role, METADATA, "SingleSignOnService") {
            if service.attribute("Binding") == Some(REDIRECT) && found.login.is_empty() {
                let address = service.attribute("Location").unwrap_or_default();
                address.clone_into(&mut found.login);
            }
        }
        for key in children(role, METADATA, "KeyDescriptor") {
            if !matches!(key.attribute("use"), None | Some("signing")) {
                continue;
            }
            let certificates = key
                .descendants()
                .filter(|node| node.has_tag_name((DSIG, "X509Certificate")));
            for certificate in certificates {
                found
                    .keys
                    .push(Key::of_certificate(&decode(&text(certificate))?)?);
            }
        }
    }
    if found.issuer.is_empty() {
        return Err("the identity provider in the metadata has no name".into());
    }
    if found.login.is_empty() {
        return Err("the metadata has no address for logins with a redirect".into());
    }
    if found.keys.is_empty() {
        return Err("the metadata has no certificate for signatures".into());
    }
    Ok(found)
}

pub(crate) fn time(text: &str) -> Option<DateTime<Utc>> {
    let time = DateTime::parse_from_rfc3339(text).ok()?;
    Some(time.with_timezone(&Utc))
}

/// What the provider needs to know about this application.
pub(crate) fn own(entity: &str, answers_to: &str) -> String {
    let mut written = String::new();
    let _ = write!(
        written,
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <md:EntityDescriptor xmlns:md=\"{METADATA}\" entityID=\"{}\">\n  \
         <md:SPSSODescriptor AuthnRequestsSigned=\"false\" WantAssertionsSigned=\"true\" \
         protocolSupportEnumeration=\"urn:oasis:names:tc:SAML:2.0:protocol\">\n    \
         <md:AssertionConsumerService index=\"0\" isDefault=\"true\" \
         Binding=\"urn:oasis:names:tc:SAML:2.0:bindings:HTTP-POST\" Location=\"{}\"/>\n  \
         </md:SPSSODescriptor>\n</md:EntityDescriptor>\n",
        attribute(entity),
        attribute(answers_to),
    );
    written
}

/// A text inside quotes, for XML and HTML.
pub(crate) fn attribute(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
