//! Messages as CloudEvents 1.0, which other platforms understand.
//!
//! Inside the application a message looks the same in every format. It is
//! packed just before the broker gets it, and unpacked when it arrives. The
//! attributes of an event are then headers that begin with `ce-`.

use std::{borrow::Cow, collections::BTreeMap};

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use crate::Envelope;

/// How messages are written. Every format can be received at any time, so the
/// services of a system can change one after the other.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum MessageFormat {
    /// The content, with the headers of Scafra.
    #[default]
    Plain,
    /// The content, with the attributes of a CloudEvent as headers.
    #[serde(rename = "cloudevents")]
    CloudEvents,
    /// One JSON document with the attributes and the content.
    #[serde(rename = "cloudevents-structured")]
    StructuredCloudEvents,
}

const TYPE: &str = "content-type";
const STRUCTURED: &str = "application/cloudevents+json";
/// Attributes that are something else in an [`Envelope`].
const TRACE: [&str; 2] = ["traceparent", "tracestate"];

/// Says what a new message is about. It is kept with the message, so an event
/// has the time at which it happened, and not that of the sending.
pub(crate) fn label(message: &mut Envelope, source: &str, kind: &str, unix_millis: i64) {
    for (name, value) in [
        ("ce-source", source.to_owned()),
        ("ce-type", kind.to_owned()),
        ("ce-time", timestamp(unix_millis)),
    ] {
        message.headers.entry(name.to_owned()).or_insert(value);
    }
}

/// The attributes of an event, without the parts that Scafra keeps elsewhere.
fn attributes(message: &Envelope) -> BTreeMap<&str, &str> {
    let mut attributes = message
        .headers
        .iter()
        .filter_map(|(name, value)| Some((name.strip_prefix("ce-")?, value.as_str())))
        .collect::<BTreeMap<_, _>>();
    attributes.insert("specversion", "1.0");
    // The id of an event from another system stays what it was there.
    attributes.entry("id").or_insert(&message.id);
    if let Some(key) = &message.key {
        attributes.entry("partitionkey").or_insert(key);
    }
    attributes
}

/// The message as the broker sends it.
pub(crate) fn pack(message: &Envelope, format: MessageFormat, system: &str) -> Envelope {
    let mut packed = message.clone();
    packed.headers.retain(|name, _| !name.starts_with("ce-"));
    match format {
        MessageFormat::Plain => return message.clone(),
        MessageFormat::CloudEvents => {
            // Each of the bindings has written it in its own way.
            let (prefix, is_encoded) = match system {
                "kafka" => ("ce_", false),
                "rabbitmq" => ("cloudEvents_", false),
                _ => ("ce-", true),
            };
            for (name, value) in attributes(message) {
                let value = if is_encoded {
                    encode(value)
                } else {
                    Cow::Borrowed(value)
                };
                packed
                    .headers
                    .insert(format!("{prefix}{name}"), value.into_owned());
            }
        }
        MessageFormat::StructuredCloudEvents => {
            let mut event = attributes(message)
                .into_iter()
                .map(|(name, value)| (name, serde_json::json!(value)))
                .collect::<BTreeMap<_, _>>();
            for name in TRACE {
                if let Some(value) = message.headers.get(name) {
                    event.insert(name, serde_json::json!(value));
                }
            }
            let kind = message.headers.get(TYPE).map(String::as_str);
            event.insert(
                "datacontenttype",
                serde_json::json!(kind.unwrap_or("application/json")),
            );
            let Some(body) = document(&event, kind, &message.body) else {
                return message.clone();
            };
            packed.body = body;
            packed
                .headers
                .insert(TYPE.to_owned(), STRUCTURED.to_owned());
        }
    }
    packed
}

/// The document of a structured event. JSON stays as it was written: a number
/// with many digits loses none of them.
fn document(
    event: &BTreeMap<&str, serde_json::Value>,
    kind: Option<&str>,
    body: &[u8],
) -> Option<Vec<u8>> {
    #[derive(Serialize)]
    struct Document<'a> {
        #[serde(flatten)]
        event: &'a BTreeMap<&'a str, serde_json::Value>,
        #[serde(skip_serializing_if = "Option::is_none")]
        data: Option<&'a RawValue>,
        #[serde(skip_serializing_if = "Option::is_none")]
        data_base64: Option<String>,
    }
    let data = kind
        .is_none_or(is_json)
        .then(|| serde_json::from_slice::<&RawValue>(body).ok())
        .flatten();
    let document = Document {
        event,
        data,
        data_base64: data
            .is_none()
            .then(|| base64::engine::general_purpose::STANDARD.encode(body)),
    };
    serde_json::to_vec(&document).ok()
}

fn is_json(kind: &str) -> bool {
    let kind = kind.split(';').next().unwrap_or_default().trim();
    kind.eq_ignore_ascii_case("application/json") || kind.ends_with("+json")
}

/// Makes an event that arrived look like every other message. Anything else
/// stays as it is, also a document that only claims to be an event: it becomes
/// a dead letter with its own content.
pub(crate) fn unpack(message: &mut Envelope) {
    let is_structured = message.headers.get(TYPE).is_some_and(|kind| {
        let kind = kind.split(';').next().unwrap_or_default().trim();
        kind.eq_ignore_ascii_case(STRUCTURED)
    });
    if is_structured {
        if let Some((attributes, body)) = read(&message.body) {
            message.body = body;
            message.headers.remove(TYPE);
            for (name, value) in attributes {
                let name = match name.as_str() {
                    "datacontenttype" => TYPE.to_owned(),
                    name => format!("ce-{name}"),
                };
                message.headers.insert(name, value);
            }
        }
    } else {
        for name in message.headers.keys().cloned().collect::<Vec<_>>() {
            let found = ["ce_", "cloudevents_", "cloudevents:"]
                .iter()
                .find_map(|prefix| name.strip_prefix(prefix));
            if let Some(attribute) = found {
                if let Some(value) = message.headers.remove(&name) {
                    message.headers.insert(format!("ce-{attribute}"), value);
                }
            } else if name.starts_with("ce-") {
                if let Some(value) = message.headers.get_mut(&name) {
                    *value = decode(value);
                }
            }
        }
    }
    if message.headers.get("ce-specversion").map(String::as_str) != Some("1.0") {
        return;
    }
    message.headers.remove("ce-specversion");
    let key = message.headers.remove("ce-partitionkey");
    message.key = message.key.take().or(key);
    for name in TRACE {
        if let Some(value) = message.headers.remove(&format!("ce-{name}")) {
            message.headers.entry(name.to_owned()).or_insert(value);
        }
    }
    if message
        .headers
        .get("ce-id")
        .is_some_and(|id| *id == message.id)
    {
        message.headers.remove("ce-id");
    }
}

/// The id of an event from another system. Two of them can use the same id, so
/// it is only the same event when the source is the same too.
pub(crate) fn id(message: &Envelope) -> Option<String> {
    use sha2::{Digest, Sha256};
    let id = message.headers.get("ce-id")?;
    let source = message.headers.get("ce-source")?;
    let mut hash = Sha256::new();
    hash.update((source.len() as u64).to_le_bytes());
    hash.update(source);
    hash.update(id);
    let hash = hash.finalize();
    Some(
        hash.iter()
            .take(16)
            .map(|byte| format!("{byte:02x}"))
            .collect(),
    )
}

fn read(body: &[u8]) -> Option<(BTreeMap<String, String>, Vec<u8>)> {
    let mut event = serde_json::from_slice::<BTreeMap<String, Box<RawValue>>>(body).ok()?;
    let text = |value: &RawValue| serde_json::from_str::<String>(value.get()).ok();
    if text(event.get("specversion")?)? != "1.0" {
        return None;
    }
    let data = event.remove("data");
    let encoded = event.remove("data_base64");
    let body = match (data, encoded) {
        (_, Some(encoded)) => base64::engine::general_purpose::STANDARD
            .decode(text(&encoded)?)
            .ok()?,
        (Some(data), None) => {
            let is_text = event
                .get("datacontenttype")
                .and_then(|kind| text(kind))
                .is_some_and(|kind| !is_json(&kind));
            match text(&data) {
                // `text/plain` is a string in the document, and text outside.
                Some(data) if is_text => data.into_bytes(),
                _ => data.get().as_bytes().to_vec(),
            }
        }
        (None, None) => b"null".to_vec(),
    };
    let mut attributes = BTreeMap::new();
    for (name, value) in event {
        // An attribute can be a number or `true` too.
        let value = text(&value).unwrap_or_else(|| value.get().to_owned());
        if value != "null" {
            attributes.insert(name, value);
        }
    }
    attributes
        .entry("datacontenttype".to_owned())
        .or_insert_with(|| "application/json".to_owned());
    Some((attributes, body))
}

/// As the binding for headers of HTTP and NATS says.
fn encode(value: &str) -> Cow<'_, str> {
    let is_plain = |byte: u8| (0x21..=0x7e).contains(&byte) && !matches!(byte, b'"' | b'%');
    if value.bytes().all(is_plain) {
        return Cow::Borrowed(value);
    }
    let mut text = String::with_capacity(value.len() + 8);
    for byte in value.bytes() {
        if is_plain(byte) {
            text.push(char::from(byte));
        } else {
            text.push_str(&format!("%{byte:02X}"));
        }
    }
    Cow::Owned(text)
}

fn decode(value: &str) -> String {
    let digit = |byte: Option<&u8>| char::from(*byte?).to_digit(16);
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while let Some(byte) = bytes.get(at) {
        match (byte, digit(bytes.get(at + 1)), digit(bytes.get(at + 2))) {
            (b'%', Some(high), Some(low)) => {
                decoded.push((high * 16 + low) as u8);
                at += 3;
            }
            _ => {
                decoded.push(*byte);
                at += 1;
            }
        }
    }
    String::from_utf8(decoded).unwrap_or_else(|_| value.to_owned())
}

/// The time as in RFC 3339, in UTC.
fn timestamp(unix_millis: i64) -> String {
    let (days, rest) = (
        unix_millis.div_euclid(86_400_000),
        unix_millis.rem_euclid(86_400_000),
    );
    // Years that begin in March have the leap day at the end.
    let days = days + 719_468;
    let (era, day) = (days.div_euclid(146_097), days.rem_euclid(146_097));
    let year = (day - day / 1_460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let day = day - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    let year = year + era * 400 + i64::from(month <= 2);
    let (hour, minute) = (rest / 3_600_000, rest / 60_000 % 60);
    let (second, milli) = (rest / 1_000 % 60, rest % 1_000);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{milli:03}Z")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn message() -> Envelope {
        let body = br#"{"order":12345678901234567890123,"text":"r\u00f8d"}"#;
        let mut message = Envelope::new("orders.placed", body.to_vec());
        message.key = Some("ann & bo".to_owned());
        let parent = "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01";
        let headers = &mut message.headers;
        headers.insert("traceparent".to_owned(), parent.to_owned());
        headers.insert("shop".to_owned(), "north".to_owned());
        label(&mut message, "/shop", "orders.placed", 1_766_702_096_789);
        message
    }

    /// As a broker does it: only the headers, the body and the key are sent.
    fn travel(packed: &Envelope) -> Envelope {
        let headers = packed
            .all_headers()
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect::<Vec<_>>();
        let body = packed.body.clone();
        Envelope::arrived(packed.topic.as_str(), None, headers, body, || {
            "a place".to_owned()
        })
    }

    #[test]
    fn a_message_arrives_as_it_was_in_every_format() {
        let message = message();
        for format in [
            MessageFormat::CloudEvents,
            MessageFormat::StructuredCloudEvents,
        ] {
            for system in ["kafka", "nats", "rabbitmq"] {
                let packed = pack(&message, format, system);
                assert_ne!(packed, message);
                assert_eq!(travel(&packed), message, "{format:?} {system}");
            }
        }
        assert_eq!(pack(&message, MessageFormat::Plain, "nats"), message);
    }

    #[test]
    fn the_attributes_are_written_as_the_bindings_say() {
        let message = message();
        let sent = pack(&message, MessageFormat::CloudEvents, "kafka").headers;
        assert_eq!(sent["ce_specversion"], "1.0");
        assert_eq!(sent["ce_id"], message.id);
        assert_eq!(sent["ce_type"], "orders.placed");
        assert_eq!(sent["ce_source"], "/shop");
        assert_eq!(sent["ce_time"], "2025-12-25T22:34:56.789Z");
        assert_eq!(sent["content-type"], "application/json");
        let sent = pack(&message, MessageFormat::CloudEvents, "nats").headers;
        assert_eq!(sent["ce-partitionkey"], "ann%20&%20bo");

        let sent = pack(&message, MessageFormat::StructuredCloudEvents, "nats");
        assert_eq!(sent.headers["content-type"], STRUCTURED);
        let text = String::from_utf8(sent.body).unwrap();
        assert!(text.contains("12345678901234567890123"), "{text}");
        assert!(text.contains(r#""traceparent":"00-0af"#), "{text}");
    }

    #[test]
    fn events_of_other_systems_are_understood() {
        let event = |source: &str| {
            let body = json!({
                "specversion": "1.0", "id": "1", "source": source, "type": "com.example.paid",
                "sequence": 7, "subject": null, "data": {"amount": 3},
            });
            let kind = "application/cloudevents+json; charset=UTF-8".to_owned();
            let headers = [("Content-Type".to_owned(), kind)];
            Envelope::arrived("paid", None, headers, body.to_string().into(), || {
                "a place".to_owned()
            })
        };
        let one = event("https://bank.example/one");
        assert_eq!(one.body, br#"{"amount":3}"#);
        assert_eq!(one.headers["ce-type"], "com.example.paid");
        assert_eq!(one.headers["ce-sequence"], "7");
        assert_eq!(one.headers["ce-id"], "1");
        assert!(!one.headers.contains_key("ce-subject"));
        // The same event twice is the same message. Another bank counts too.
        assert_eq!(one.id, event("https://bank.example/one").id);
        assert_ne!(one.id, event("https://bank.example/two").id);

        let binary = [
            ("cloudEvents:specversion", "1.0"),
            ("cloudEvents:id", "1"),
            ("cloudEvents:source", "https://bank.example/one"),
        ];
        let binary = binary.map(|(name, value)| (name.to_owned(), value.to_owned()));
        let binary = Envelope::arrived("paid", None, binary, b"{}".to_vec(), String::new);
        assert_eq!(binary.id, one.id);
    }

    #[test]
    fn what_is_no_event_stays_as_it_was() {
        let kind = (TYPE.to_owned(), STRUCTURED.to_owned());
        for body in ["no json", r#"{"specversion":"2.0"}"#, "[]", "{}"] {
            let headers = [kind.clone()];
            let message = Envelope::arrived("paid", None, headers, body.into(), || "p".to_owned());
            assert_eq!(message.body, body.as_bytes());
            assert_eq!(message.id, "p");
        }
        assert_eq!(decode("50% off %2 %zz %41"), "50% off %2 %zz A");
        let mut picture = Envelope::new("pictures", vec![0, 159, 146, 150]);
        let headers = &mut picture.headers;
        headers.insert(TYPE.to_owned(), "image/png".to_owned());
        label(&mut picture, "/shop", "pictures", 0);
        let packed = pack(&picture, MessageFormat::StructuredCloudEvents, "kafka");
        assert_eq!(travel(&packed), picture);
    }
}
