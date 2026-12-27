//! Reads signed XML.
//!
//! A signature covers a part of a document, and most weaknesses in SAML come
//! from checking one part and reading another. So [`signed`] answers with the
//! bytes that were signed, in their canonical form, and everything else in this
//! crate reads those and nothing else.

use std::{
    borrow::Cow,
    collections::{BTreeMap, HashSet},
    fmt::Write as _,
};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use ring::{digest, signature};
use roxmltree::{Document, Node, ParsingOptions};
use x509_parser::prelude::{FromDer, X509Certificate};

/// Of the elements of a signature.
const DSIG: &str = "http://www.w3.org/2000/09/xmldsig#";
/// Exclusive canonical XML. There are no comments, so the variant with them is
/// the same.
const EXCLUSIVE: &str = "http://www.w3.org/2001/10/xml-exc-c14n#";
const EXCLUSIVE_WITH_COMMENTS: &str = "http://www.w3.org/2001/10/xml-exc-c14n#WithComments";
const ENVELOPED: &str = "http://www.w3.org/2000/09/xmldsig#enveloped-signature";

/// More than any answer needs.
const LARGEST: usize = 1024 * 1024;
const MOST_NODES: u32 = 20_000;
const DEEPEST: usize = 64;

/// Why a document is refused.
pub(crate) type Refused = Cow<'static, str>;

/// Parses a document that a stranger may have written.
pub(crate) fn parse(text: &str) -> Result<Document<'_>, Refused> {
    if text.len() > LARGEST {
        return Err("the document is too large".into());
    }
    let options = ParsingOptions {
        // No entities, which could name files or grow without end.
        allow_dtd: false,
        nodes_limit: MOST_NODES,
        ..ParsingOptions::default()
    };
    let document = Document::parse_with_options(text, options)
        .map_err(|error| format!("the document is not XML: {error}"))?;
    let mut depth = 0_usize;
    let mut next = Some(document.root());
    while let Some(node) = next {
        next = node.first_child().inspect(|_| depth += 1).or_else(|| {
            let mut node = node;
            loop {
                if let Some(sibling) = node.next_sibling() {
                    return Some(sibling);
                }
                node = node.parent()?;
                depth = depth.saturating_sub(1);
            }
        });
        if depth > DEEPEST {
            return Err("the document is too deep".into());
        }
    }
    Ok(document)
}

/// The same for an answer, where a comment could split a name in two.
pub(crate) fn parse_strictly(text: &str) -> Result<Document<'_>, Refused> {
    let document = parse(text)?;
    if document
        .descendants()
        .any(|node| node.is_comment() || node.is_pi())
    {
        return Err("the document has comments or instructions".into());
    }
    Ok(document)
}

/// All the text directly in an element.
pub(crate) fn text(node: Node<'_, '_>) -> String {
    let texts = node.children().filter(Node::is_text);
    let text = texts.filter_map(|node| node.text()).collect::<String>();
    text.trim().to_owned()
}

/// The elements directly in another one with this name.
pub(crate) fn children<'a, 'input: 'a>(
    node: Node<'a, 'input>,
    namespace: &'static str,
    name: &'static str,
) -> impl Iterator<Item = Node<'a, 'input>> {
    node.children()
        .filter(move |child| child.has_tag_name((namespace, name)))
}

/// The element with this name, when there is exactly one.
pub(crate) fn only<'a, 'input: 'a>(
    node: Node<'a, 'input>,
    namespace: &'static str,
    name: &'static str,
) -> Result<Node<'a, 'input>, Refused> {
    let mut found = children(node, namespace, name);
    match (found.next(), found.next()) {
        (Some(child), None) => Ok(child),
        (None, _) => Err(format!("there is no {name}").into()),
        _ => Err(format!("there is more than one {name}").into()),
    }
}

pub(crate) fn decode(text: &str) -> Result<Vec<u8>, Refused> {
    let text = text
        .chars()
        .filter(|character| !character.is_ascii_whitespace());
    STANDARD
        .decode(text.collect::<String>())
        .map_err(|_| "something is not base64".into())
}

// Keys.

/// A key that signatures are checked with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Key {
    Rsa(Vec<u8>),
    P256(Vec<u8>),
    P384(Vec<u8>),
}

impl Key {
    /// The key in a certificate. The other things in it are not used: whoever
    /// wrote the configuration, or the metadata, says that this is the key.
    pub(crate) fn of_certificate(der: &[u8]) -> Result<Self, Refused> {
        let (_, certificate) = X509Certificate::from_der(der)
            .map_err(|error| format!("a certificate cannot be read: {error}"))?;
        let key = certificate.public_key();
        let bytes = key.subject_public_key.data.to_vec();
        match key.algorithm.algorithm.to_id_string().as_str() {
            "1.2.840.113549.1.1.1" => Ok(Self::Rsa(bytes)),
            // An uncompressed point is one byte and the two numbers.
            "1.2.840.10045.2.1" if bytes.len() == 65 => Ok(Self::P256(bytes)),
            "1.2.840.10045.2.1" if bytes.len() == 97 => Ok(Self::P384(bytes)),
            other => Err(format!("a certificate has a key of the kind {other}").into()),
        }
    }

    /// Whether the signature is right. SHA-1 and short RSA keys never are.
    fn verifies(&self, algorithm: &str, message: &[u8], signature: &[u8]) -> bool {
        const MORE: &str = "http://www.w3.org/2001/04/xmldsig-more#";
        let Some(name) = algorithm.strip_prefix(MORE) else {
            return false;
        };
        let (way, key): (&dyn signature::VerificationAlgorithm, _) = match (self, name) {
            (Self::Rsa(key), "rsa-sha256") => (&signature::RSA_PKCS1_2048_8192_SHA256, key),
            (Self::Rsa(key), "rsa-sha384") => (&signature::RSA_PKCS1_2048_8192_SHA384, key),
            (Self::Rsa(key), "rsa-sha512") => (&signature::RSA_PKCS1_2048_8192_SHA512, key),
            (Self::P256(key), "ecdsa-sha256") => (&signature::ECDSA_P256_SHA256_FIXED, key),
            (Self::P384(key), "ecdsa-sha384") => (&signature::ECDSA_P384_SHA384_FIXED, key),
            _ => return false,
        };
        signature::UnparsedPublicKey::new(way, key)
            .verify(message, signature)
            .is_ok()
    }
}

// Signatures.

/// Whether an element has a signature of its own.
pub(crate) fn is_signed(node: Node<'_, '_>) -> bool {
    children(node, DSIG, "Signature").next().is_some()
}

/// The signed bytes of an element that has one signature of its own, when one of
/// the keys made it.
pub(crate) fn signed(element: Node<'_, '_>, keys: &[Key]) -> Result<String, Refused> {
    let signature = only(element, DSIG, "Signature")?;
    let info = only(signature, DSIG, "SignedInfo")?;
    let method = only(info, DSIG, "CanonicalizationMethod")?;
    let listed = exclusive(method)?;
    // What it says is read after the signature on it has been checked.
    let info = canonical(info, None, &listed);
    let value = decode(&text(only(signature, DSIG, "SignatureValue")?))?;

    let parsed = parse(&info)?;
    let info_node = parsed.root_element();
    let algorithm = only(info_node, DSIG, "SignatureMethod")?;
    let algorithm = algorithm.attribute("Algorithm").unwrap_or_default();
    if !keys
        .iter()
        .any(|key| key.verifies(algorithm, info.as_bytes(), &value))
    {
        return Err(format!("no known key made the signature ({algorithm})").into());
    }

    let reference = only(info_node, DSIG, "Reference")?;
    let id = element.attribute("ID").filter(|id| !id.is_empty());
    let id = id.ok_or("the signed element has no ID")?;
    if reference
        .attribute("URI")
        .and_then(|uri| uri.strip_prefix('#'))
        != Some(id)
    {
        return Err("the signature belongs to another element".into());
    }
    let mut ids = HashSet::new();
    let known = element.document().descendants();
    if !known
        .filter_map(|node| node.attribute("ID"))
        .all(|id| ids.insert(id))
    {
        return Err("two elements have the same ID".into());
    }

    let transforms = only(reference, DSIG, "Transforms")?;
    let transforms = children(transforms, DSIG, "Transform").collect::<Vec<_>>();
    let [enveloped, canonicalization] = transforms.as_slice() else {
        return Err("the signature has other transforms than expected".into());
    };
    if enveloped.attribute("Algorithm") != Some(ENVELOPED) {
        return Err("the first transform is not that of an enveloped signature".into());
    }
    let content = canonical(element, Some(signature), &exclusive(*canonicalization)?);

    let method = only(reference, DSIG, "DigestMethod")?;
    let method = match method.attribute("Algorithm").unwrap_or_default() {
        "http://www.w3.org/2001/04/xmlenc#sha256" => &digest::SHA256,
        "http://www.w3.org/2001/04/xmldsig-more#sha384" => &digest::SHA384,
        "http://www.w3.org/2001/04/xmlenc#sha512" => &digest::SHA512,
        other => return Err(format!("the digest {other} is not accepted").into()),
    };
    let expected = decode(&text(only(reference, DSIG, "DigestValue")?))?;
    if digest::digest(method, content.as_bytes()).as_ref() != expected {
        return Err("the content is not what was signed".into());
    }
    Ok(content)
}

/// The prefixes that a method for canonical XML names. Other methods are
/// refused.
fn exclusive(method: Node<'_, '_>) -> Result<Vec<String>, Refused> {
    let algorithm = method.attribute("Algorithm").unwrap_or_default();
    if !matches!(algorithm, EXCLUSIVE | EXCLUSIVE_WITH_COMMENTS) {
        return Err(format!("the method {algorithm} for canonical XML is not accepted").into());
    }
    let listed = children(method, EXCLUSIVE, "InclusiveNamespaces").next();
    let listed = listed.and_then(|node| node.attribute("PrefixList"));
    let listed = listed.unwrap_or_default().split_whitespace();
    Ok(listed
        .map(|prefix| if prefix == "#default" { "" } else { prefix })
        .map(str::to_owned)
        .collect())
}

/// Exclusive canonical XML 1.0 of an element, without one of its children.
///
/// `listed` are the prefixes that are handled as in inclusive canonical XML.
fn canonical(element: Node<'_, '_>, without: Option<Node<'_, '_>>, listed: &[String]) -> String {
    let mut written = String::new();
    write_element(element, without, listed, &BTreeMap::new(), &mut written);
    written
}

fn write_element(
    element: Node<'_, '_>,
    without: Option<Node<'_, '_>>,
    listed: &[String],
    outside: &BTreeMap<String, String>,
    written: &mut String,
) {
    let source = element.document().input_text();
    let name = tag(&source[element.range()]);
    let mut known = BTreeMap::new();
    for namespace in element.namespaces() {
        known.insert(namespace.name().unwrap_or_default(), namespace.uri());
    }
    let mut attributes = element
        .attributes()
        .map(|attribute| (attribute, &source[attribute.range_qname()]))
        .collect::<Vec<_>>();
    attributes
        .sort_by_key(|(attribute, _)| (attribute.namespace().unwrap_or(""), attribute.name()));

    let mut needed = vec![prefix(name)];
    needed.extend(
        attributes
            .iter()
            .map(|(_, name)| prefix(name))
            .filter(|prefix| !prefix.is_empty()),
    );
    needed.extend(
        listed
            .iter()
            .map(String::as_str)
            .filter(|prefix| prefix.is_empty() || known.contains_key(prefix)),
    );
    needed.sort_unstable();
    needed.dedup();

    let mut inside = outside.clone();
    let _ = write!(written, "<{name}");
    for prefix in needed.into_iter().filter(|prefix| *prefix != "xml") {
        let address = known.get(prefix).copied().unwrap_or_default();
        if outside.get(prefix).map_or("", String::as_str) == address {
            continue;
        }
        inside.insert(prefix.to_owned(), address.to_owned());
        let colon = if prefix.is_empty() { "" } else { ":" };
        let _ = write!(written, " xmlns{colon}{prefix}=\"");
        escape(address, true, written);
        written.push('"');
    }
    for (attribute, name) in attributes {
        let _ = write!(written, " {name}=\"");
        escape(attribute.value(), true, written);
        written.push('"');
    }
    written.push('>');
    for child in element.children() {
        if child.is_element() {
            if Some(child) != without {
                write_element(child, None, listed, &inside, written);
            }
        } else if child.is_text() {
            escape(child.text().unwrap_or_default(), false, written);
        }
    }
    let _ = write!(written, "</{name}>");
}

/// The name in `<name …`, as it was written.
fn tag(source: &str) -> &str {
    let source = source.strip_prefix('<').unwrap_or(source);
    let end = source
        .find(|character: char| character.is_ascii_whitespace() || matches!(character, '>' | '/'));
    &source[..end.unwrap_or(source.len())]
}

fn prefix(name: &str) -> &str {
    name.split_once(':').map_or("", |(prefix, _)| prefix)
}

fn escape(text: &str, is_attribute: bool, written: &mut String) {
    for character in text.chars() {
        match character {
            '&' => written.push_str("&amp;"),
            '<' => written.push_str("&lt;"),
            '>' if !is_attribute => written.push_str("&gt;"),
            '"' if is_attribute => written.push_str("&quot;"),
            '\t' if is_attribute => written.push_str("&#x9;"),
            '\n' if is_attribute => written.push_str("&#xA;"),
            '\r' => written.push_str("&#xD;"),
            other => written.push(other),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exclusive_form(text: &str, name: &str, listed: &[&str]) -> String {
        let document = parse(text).expect("XML");
        let mut nodes = document.descendants();
        let node = nodes.find(|node| node.tag_name().name() == name);
        let listed = listed.iter().map(|&prefix| prefix.to_owned());
        canonical(
            node.expect("it is there"),
            None,
            &listed.collect::<Vec<_>>(),
        )
    }

    #[test]
    fn canonical_xml_is_as_the_standard_says() {
        // From the recommendation, section 2.2.
        let text = r#"<n0:local xmlns:n0="foo:bar" xmlns:n3="ftp://example.org"><n1:elem2 xmlns:n1="http://example.net" xml:lang="en"><n3:stuff xmlns:n3="ftp://example.org"/></n1:elem2></n0:local>"#;
        assert_eq!(
            exclusive_form(text, "elem2", &[]),
            r#"<n1:elem2 xmlns:n1="http://example.net" xml:lang="en"><n3:stuff xmlns:n3="ftp://example.org"></n3:stuff></n1:elem2>"#
        );
        assert_eq!(
            exclusive_form(text, "elem2", &["n0", "nothing"]),
            r#"<n1:elem2 xmlns:n0="foo:bar" xmlns:n1="http://example.net" xml:lang="en"><n3:stuff xmlns:n3="ftp://example.org"></n3:stuff></n1:elem2>"#
        );
    }

    #[test]
    fn canonical_xml_sorts_and_escapes() {
        let text = "<a xmlns='urn:a' xmlns:z='urn:1' xmlns:b='urn:2' b:x='1' z:y='2' c='&quot;&#9;&lt;>' a = 'x\ny'\n><b xmlns=''/>\r\n<![CDATA[<&]]>&#13;<c/ ></a>".replace("/ >", "/>");
        assert_eq!(
            exclusive_form(&text, "a", &[]),
            "<a xmlns=\"urn:a\" xmlns:b=\"urn:2\" xmlns:z=\"urn:1\" a=\"x y\" c=\"&quot;&#x9;&lt;>\" z:y=\"2\" b:x=\"1\"><b xmlns=\"\"></b>\n&lt;&amp;&#xD;<c></c></a>"
        );
    }

    #[test]
    fn documents_that_are_traps_are_refused() {
        let entity = "<!DOCTYPE a [<!ENTITY b \"c\">]><a>&b;</a>";
        assert!(parse(entity).is_err());
        let deep = "<a>".repeat(65) + &"</a>".repeat(65);
        assert_eq!(parse(&deep).err(), Some("the document is too deep".into()));
        let fine = "<a><b/></a>";
        assert!(parse(fine).is_ok());
        let wide = format!("<a>{}</a>", "<b/>".repeat(1000));
        assert!(parse(&wide).is_ok());
        assert!(parse(&format!("<a>{}</a>", "<b/>".repeat(30_000))).is_err());
        assert!(parse_strictly("<a>ada<!-- -->.evil</a>").is_err());
        assert!(parse_strictly("<a><?x y?></a>").is_err());
        assert!(parse_strictly("<?xml version=\"1.0\"?><a/>").is_ok());
    }
}
