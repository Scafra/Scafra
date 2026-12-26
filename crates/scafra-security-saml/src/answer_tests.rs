//! The answers in `tests/data` were signed by xmlsec1.

use chrono::{TimeDelta, TimeZone, Utc};
use x509_parser::pem::Pem;

use super::*;
use crate::xml::Key;

const PLAIN: &str = include_str!("../tests/data/assertion.xml");
const RESPONSE: &str = include_str!("../tests/data/response.xml");
const BOTH: &str = include_str!("../tests/data/both.xml");
const EC: &str = include_str!("../tests/data/ec.xml");

fn key(pem: &[u8]) -> Key {
    let pem = Pem::iter_from_buffer(pem)
        .next()
        .expect("one")
        .expect("PEM");
    Key::of_certificate(&pem.contents).expect("a key")
}

fn provider() -> IdentityProvider {
    IdentityProvider {
        issuer: "https://idp.example.com".to_owned(),
        login: "https://idp.example.com/sso".to_owned(),
        keys: vec![
            key(include_bytes!("../tests/data/ec.pem")),
            key(include_bytes!("../tests/data/rsa.pem")),
        ],
    }
}

fn check_with(
    answer: &str,
    change: impl FnOnce(&mut Expected<'_>),
) -> Result<(Assertion, String), Refused> {
    let provider = provider();
    let requests = ["_before".to_owned(), "_request".to_owned()];
    let mut expected = Expected {
        provider: &provider,
        entity: "https://shop.example.com/login/saml/metadata",
        address: "https://shop.example.com/login/saml/callback",
        requests: &requests,
        now: Utc
            .with_ymd_and_hms(2026, 1, 1, 12, 1, 0)
            .single()
            .expect("a time"),
    };
    change(&mut expected);
    check(answer, &expected)
}

fn why_not(answer: &str) -> String {
    check_with(answer, |_| {})
        .expect_err("it must be refused")
        .into_owned()
}

#[test]
fn answers_signed_by_another_library_are_read() {
    for answer in [PLAIN, RESPONSE, BOTH, EC] {
        let (assertion, request) = check_with(answer, |_| {}).expect("it is valid");
        assert_eq!(request, "_request");
        assert_eq!(assertion.name_id.as_deref(), Some("ada@example.com"));
        assert_eq!(assertion.list("groups"), ["staff", "Køb & salg <1>"]);
        assert_eq!(assertion.attribute("display"), Some("Ada <Lovelace>"));
        assert_eq!(assertion.attribute("nothing"), None);
    }
}

#[test]
fn weak_and_unknown_signatures_are_refused() {
    for answer in [
        include_str!("../tests/data/sha1.xml"),
        include_str!("../tests/data/stranger.xml"),
        // Signed by somebody whose key is in the answer itself.
        include_str!("../tests/data/short.xml"),
    ] {
        assert!(
            why_not(answer).contains("no known key"),
            "{}",
            why_not(answer)
        );
    }
    let short = key(include_bytes!("../tests/data/short.pem"));
    let mut known = provider();
    known.keys = vec![short];
    let answer = check(
        include_str!("../tests/data/short.xml"),
        &Expected {
            provider: &known,
            entity: "",
            address: "",
            requests: &[],
            now: chrono::DateTime::UNIX_EPOCH,
        },
    );
    assert!(answer.expect_err("1024 bits").contains("no known key"));
}

#[test]
fn a_changed_answer_is_refused() {
    for (from, to) in [
        ("ada@example.com", "eve@example.com"),
        (">staff<", ">admin<"),
        ("12:05:00Z", "23:05:00Z"),
        ("xsi:type", "xsi:other"),
        ("</saml:NameID>", " </saml:NameID>"),
        // In the signature.
        ("PrefixList=\"xs #default\"", "PrefixList=\"xs\""),
        ("xmlenc#sha256", "xmlenc#sha512"),
    ] {
        for answer in [PLAIN, RESPONSE, BOTH] {
            let changed = answer.replace(from, to);
            if changed != answer {
                let _ = why_not(&changed);
            }
        }
    }
    let unsigned = |answer: &str| {
        let begin = answer.find("<ds:Signature ").expect("a signature");
        let end = answer.find("</ds:Signature>").expect("its end") + "</ds:Signature>".len();
        format!("{}{}", &answer[..begin], &answer[end..])
    };
    assert_eq!(why_not(&unsigned(PLAIN)), "there is no Signature");
    // The outer signature is gone, and the inner one is by a stranger.
    assert!(why_not(&unsigned(BOTH)).contains("no known key"));
}

/// The known ways to have one assertion checked and another one read.
#[test]
fn a_signed_part_cannot_vouch_for_another_one() {
    let begin = PLAIN.find("<saml:Assertion").expect("an assertion");
    let end = PLAIN.find("</saml:Assertion>").expect("its end") + "</saml:Assertion>".len();
    let good = &PLAIN[begin..end];
    let signature = &good[good.find("<ds:Signature ").expect("a signature")
        ..good.find("</ds:Signature>").expect("its end") + "</ds:Signature>".len()];
    let bare = good.replace(signature, "");
    let evil = bare.replace("ada@", "eve@").replace("_assertion", "_evil");
    let whole = |assertions: &str| format!("{}{assertions}{}", &PLAIN[..begin], &PLAIN[end..]);

    let inside = |outer: &str, name: &str, content: &str| {
        outer.replace(&format!("</{name}>"), &format!("{content}</{name}>"))
    };
    let with_evil_id = evil.replace("_evil", "_assertion");
    let traps = [
        // Next to each other, in both orders.
        whole(&format!("{evil}{good}")),
        whole(&format!("{good}{evil}")),
        // The good one inside the evil one, with and without its signature.
        whole(&inside(&evil, "saml:Assertion", good)),
        whole(&evil.replace("<saml:Subject>", &format!("{signature}<saml:Subject>"))),
        whole(&with_evil_id.replace("<saml:Subject>", &format!("{signature}<saml:Subject>"))),
        // The good one inside the signature of the evil one.
        whole(&evil.replace(
            "<saml:Subject>",
            &format!(
                "{}<saml:Subject>",
                inside(
                    signature,
                    "ds:Signature",
                    &format!("<ds:Object>{bare}</ds:Object>")
                )
            ),
        )),
        // Both have the same ID.
        whole(&format!(
            "{good}<samlp:Extensions>{with_evil_id}</samlp:Extensions>"
        )),
        // Two signatures.
        whole(&good.replace(signature, &format!("{signature}{signature}"))),
    ];
    for (number, trap) in traps.iter().enumerate() {
        let answer = check_with(trap, |_| {});
        assert!(answer.is_err(), "trap {number}: {answer:?}");
    }
    // A stranger can add things around it, and what is read stays the same.
    let around = whole(&format!(
        "<samlp:Extensions>{evil}</samlp:Extensions>{good}"
    ));
    let (assertion, _) = check_with(&around, |_| {}).expect("the signed one is valid");
    assert_eq!(assertion.name_id.as_deref(), Some("ada@example.com"));
    // A comment would end the name early for many readers.
    let split = PLAIN.replace("ada@example.com", "ada@example.com<!-- -->.evil.example");
    assert!(why_not(&split).contains("comments"));
}

#[test]
fn an_answer_must_fit_the_login() {
    let refuse = |change: &dyn Fn(&mut Expected<'_>)| {
        for answer in [PLAIN, RESPONSE] {
            assert!(check_with(answer, |expected| change(expected)).is_err());
        }
    };
    refuse(&|expected| expected.entity = "https://other.example.com");
    refuse(&|expected| expected.address = "https://other.example.com/login/saml/callback");
    refuse(&|expected| expected.requests = &[]);
    refuse(&|expected| expected.now += TimeDelta::minutes(6));
    refuse(&|expected| expected.now -= TimeDelta::minutes(8));
    let other = IdentityProvider {
        issuer: "https://other.example.com".to_owned(),
        ..provider()
    };
    for answer in [PLAIN, RESPONSE] {
        let requests = ["_request".to_owned()];
        let expected = Expected {
            provider: &other,
            entity: "https://shop.example.com/login/saml/metadata",
            address: "https://shop.example.com/login/saml/callback",
            requests: &requests,
            now: Utc
                .with_ymd_and_hms(2026, 1, 1, 12, 1, 0)
                .single()
                .expect("a time"),
        };
        let reason = check(answer, &expected).expect_err("another provider");
        assert!(reason.contains("another identity provider"), "{reason}");
    }
    // The clocks may differ a little.
    let late = check_with(PLAIN, |expected| expected.now += TimeDelta::seconds(290));
    assert!(late.is_ok(), "{late:?}");

    let refused = PLAIN.replace("status:Success", "status:Responder");
    assert!(why_not(&refused).contains("Responder"));
    assert!(why_not("<a/>").contains("not a Response"));
    let encrypted = PLAIN.replace("saml:Assertion", "saml:EncryptedAssertion");
    assert!(why_not(&encrypted).contains("encrypted"));
}

#[test]
fn metadata_is_read() {
    use crate::metadata::{own, read};
    let pem = include_str!("../tests/data/rsa.pem");
    let lines = pem.lines().filter(|line| !line.starts_with('-'));
    let certificate = lines.collect::<Vec<_>>().join("\n");
    let one = |name: &str, more: &str| {
        format!(
            "<EntityDescriptor xmlns=\"urn:oasis:names:tc:SAML:2.0:metadata\" entityID=\"{name}\" {more}>\
             <IDPSSODescriptor protocolSupportEnumeration=\"urn:oasis:names:tc:SAML:2.0:protocol\">\
             <KeyDescriptor use=\"encryption\"><broken/></KeyDescriptor>\
             <KeyDescriptor use=\"signing\"><KeyInfo xmlns=\"http://www.w3.org/2000/09/xmldsig#\"><X509Data><X509Certificate>\n{certificate}\n</X509Certificate></X509Data></KeyInfo></KeyDescriptor>\
             <SingleSignOnService Binding=\"urn:oasis:names:tc:SAML:2.0:bindings:HTTP-POST\" Location=\"https://idp/post\"/>\
             <SingleSignOnService Binding=\"urn:oasis:names:tc:SAML:2.0:bindings:HTTP-Redirect\" Location=\"https://idp/sso?a=1&amp;b=2\"/>\
             </IDPSSODescriptor></EntityDescriptor>"
        )
    };
    let now = Utc
        .with_ymd_and_hms(2026, 1, 1, 0, 0, 0)
        .single()
        .expect("a time");
    let read = |text: &str, issuer| read(text, issuer, now);
    let single = one("https://idp", "validUntil=\"2027-01-01T00:00:00Z\"");
    let provider = read(&single, None).expect("a provider");
    assert_eq!(provider.login, "https://idp/sso?a=1&b=2");
    assert_eq!(provider.keys, [key(pem.as_bytes())]);
    assert!(read(&single, Some("https://other")).is_err());
    assert!(read(&one("a", "validUntil=\"2025-01-01T00:00:00Z\""), None).is_err());
    let several = format!(
        "<EntitiesDescriptor xmlns=\"urn:oasis:names:tc:SAML:2.0:metadata\">{}{}</EntitiesDescriptor>",
        one("a", ""),
        one("b", "")
    );
    assert!(read(&several, None)
        .expect_err("two")
        .contains("saml.issuer"));
    assert_eq!(read(&several, Some("b")).expect("b").issuer, "b");
    // Our own metadata is no identity provider.
    let ours = own("https://shop/\"<", "https://shop/login/saml/callback");
    assert!(
        ours.contains("entityID=\"https://shop/&quot;&lt;\""),
        "{ours}"
    );
    assert!(read(&ours, None).is_err());
}
