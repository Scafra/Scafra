//! Checks what a browser brings from the identity provider.

use std::collections::BTreeMap;

use chrono::{DateTime, TimeDelta, Utc};
use roxmltree::Node;

use crate::{
    metadata::{time, IdentityProvider},
    xml::{children, is_signed, only, parse_strictly, signed, text, Refused},
    Assertion,
};

const PROTOCOL: &str = "urn:oasis:names:tc:SAML:2.0:protocol";
const ASSERTION: &str = "urn:oasis:names:tc:SAML:2.0:assertion";
const SUCCESS: &str = "urn:oasis:names:tc:SAML:2.0:status:Success";
const BEARER: &str = "urn:oasis:names:tc:SAML:2.0:cm:bearer";

/// How much two clocks may differ.
const SKEW: TimeDelta = TimeDelta::seconds(60);

/// What an answer must fit.
pub(crate) struct Expected<'a> {
    pub(crate) provider: &'a IdentityProvider,
    /// What this application is called.
    pub(crate) entity: &'a str,
    /// Where the answer was to be sent.
    pub(crate) address: &'a str,
    /// The logins that this browser has begun.
    pub(crate) requests: &'a [String],
    pub(crate) now: DateTime<Utc>,
}

/// The assertion in an answer, and the login that it belongs to.
pub(crate) fn check(answer: &str, expected: &Expected<'_>) -> Result<(Assertion, String), Refused> {
    let document = parse_strictly(answer)?;
    let response = document.root_element();
    if !response.has_tag_name((PROTOCOL, "Response")) {
        return Err("it is not a Response".into());
    }
    // Nothing is known about these yet, but they say best what is wrong.
    let status = only(response, PROTOCOL, "Status")?;
    let status = only(status, PROTOCOL, "StatusCode")?;
    if status.attribute("Value") != Some(SUCCESS) {
        let mut codes = status
            .descendants()
            .filter_map(|code| code.attribute("Value"));
        let code = codes.next_back().unwrap_or_default();
        return Err(format!("the identity provider answered with {code:?}").into());
    }
    if document
        .descendants()
        .any(|node| node.has_tag_name((ASSERTION, "EncryptedAssertion")))
    {
        return Err("the assertion is encrypted; turn that off at the identity provider".into());
    }

    // From here on, only signed bytes are read.
    let keys = &expected.provider.keys;
    let response_was_signed = is_signed(response);
    let content = if response_was_signed {
        signed(response, keys)?
    } else {
        signed(only(response, ASSERTION, "Assertion")?, keys)?
    };
    let document = parse_strictly(&content)?;
    let root = document.root_element();
    let assertion = if response_was_signed {
        envelope(root, expected)?;
        only(root, ASSERTION, "Assertion")?
    } else {
        root
    };
    if !assertion.has_tag_name((ASSERTION, "Assertion")) {
        return Err("the signed element is no Assertion".into());
    }
    if assertion.attribute("Version") != Some("2.0") {
        return Err("the assertion has another version".into());
    }
    if text(only(assertion, ASSERTION, "Issuer")?) != expected.provider.issuer {
        return Err("the assertion comes from another identity provider".into());
    }
    conditions(only(assertion, ASSERTION, "Conditions")?, expected)?;
    if children(assertion, ASSERTION, "AuthnStatement")
        .next()
        .is_none()
    {
        return Err("the assertion does not say that somebody signed in".into());
    }
    let subject = only(assertion, ASSERTION, "Subject")?;
    let request = children(subject, ASSERTION, "SubjectConfirmation")
        .filter(|confirmation| confirmation.attribute("Method") == Some(BEARER))
        .find_map(|confirmation| confirmed(confirmation, expected))
        .ok_or("the assertion does not belong to a login that this browser has begun here")?;

    let name = children(subject, ASSERTION, "NameID").next();
    let format = name.and_then(|name| name.attribute("Format"));
    let mut attributes = BTreeMap::<String, Vec<String>>::new();
    for statement in children(assertion, ASSERTION, "AttributeStatement") {
        for attribute in children(statement, ASSERTION, "Attribute") {
            let Some(name) = attribute.attribute("Name") else {
                continue;
            };
            let values = children(attribute, ASSERTION, "AttributeValue").map(text);
            attributes
                .entry(name.to_owned())
                .or_default()
                .extend(values);
        }
    }
    let assertion = Assertion {
        name_id: name.map(text).filter(|name| !name.is_empty()),
        name_id_format: format.map(str::to_owned),
        attributes,
    };
    Ok((assertion, request))
}

/// The element around the assertion, when it is signed too.
fn envelope(response: Node<'_, '_>, expected: &Expected<'_>) -> Result<(), Refused> {
    let issuer = children(response, ASSERTION, "Issuer").next();
    if issuer.is_some_and(|issuer| text(issuer) != expected.provider.issuer) {
        return Err("the answer comes from another identity provider".into());
    }
    let destination = response.attribute("Destination").unwrap_or_default();
    if !destination.is_empty() && destination != expected.address {
        return Err(format!("the answer was meant for {destination}").into());
    }
    Ok(())
}

fn is_now(node: Node<'_, '_>, now: DateTime<Utc>) -> bool {
    let begins = node.attribute("NotBefore").map(time);
    let ends = node.attribute("NotOnOrAfter").map(time);
    // A time that cannot be read counts as wrong.
    begins.is_none_or(|begins| begins.is_some_and(|begins| begins <= now + SKEW))
        && ends.is_none_or(|ends| ends.is_some_and(|ends| ends > now - SKEW))
}

fn conditions(conditions: Node<'_, '_>, expected: &Expected<'_>) -> Result<(), Refused> {
    if !is_now(conditions, expected.now) {
        return Err("the assertion is not valid now; compare the clocks of the two servers".into());
    }
    let mut is_for_us = false;
    for condition in conditions.children().filter(Node::is_element) {
        let name = condition.tag_name();
        match (name.namespace(), name.name()) {
            (Some(ASSERTION), "AudienceRestriction") => {
                let mut audiences = children(condition, ASSERTION, "Audience");
                if !audiences.any(|audience| text(audience) == expected.entity) {
                    return Err("the assertion is meant for another application".into());
                }
                is_for_us = true;
            }
            // Every assertion is used once here, and none is passed on.
            (Some(ASSERTION), "OneTimeUse" | "ProxyRestriction") => {}
            (_, other) => return Err(format!("the condition {other} is not known").into()),
        }
    }
    if is_for_us {
        Ok(())
    } else {
        Err("the assertion does not say which application it is for".into())
    }
}

/// The login that a confirmation answers.
fn confirmed(confirmation: Node<'_, '_>, expected: &Expected<'_>) -> Option<String> {
    let data = only(confirmation, ASSERTION, "SubjectConfirmationData").ok()?;
    let request = data.attribute("InResponseTo")?;
    let is_ours = data.attribute("Recipient") == Some(expected.address)
        && data.attribute("NotOnOrAfter").is_some()
        && is_now(data, expected.now)
        && expected.requests.iter().any(|known| known == request);
    is_ours.then(|| request.to_owned())
}

#[cfg(test)]
#[path = "answer_tests.rs"]
mod tests;
