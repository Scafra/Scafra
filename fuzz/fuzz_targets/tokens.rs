//! Only a token that this application signed, and that is valid now, opens a
//! route.
#![no_main]
use std::time::{SystemTime, UNIX_EPOCH};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use hmac::{Hmac, KeyInit, Mac};
use libfuzzer_sys::fuzz_target;
use scafra_fuzz::{enters, SECRET};
use serde::Deserialize;
use sha2::Sha256;

fn signed(head: &str, claims: &str, secret: &[u8]) -> String {
    let text = format!("{}.{}", URL_SAFE_NO_PAD.encode(head), URL_SAFE_NO_PAD.encode(claims));
    let mut mac = Hmac::<Sha256>::new_from_slice(secret).expect("any length");
    mac.update(text.as_bytes());
    format!("Bearer {text}.{}", URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes()))
}

#[derive(Deserialize)]
struct Head {
    alg: String,
}

/// Other claims are ignored, as the application does: a claim it does not know,
/// such as a number too large for JSON in Rust, does not make a token wrong.
#[derive(Deserialize)]
struct Times {
    exp: Option<f64>,
    nbf: Option<f64>,
}

/// Read again here, in the simplest way: is this token for now?
fn is_valid(head: &str, claims: &str) -> bool {
    let (Ok(head), Ok(claims)) = (serde_json::from_str::<Head>(head), serde_json::from_str::<Times>(claims)) else {
        return false;
    };
    let now = SystemTime::now().duration_since(UNIX_EPOCH).expect("after 1970").as_secs() as f64;
    // The clocks of two computers may differ by a minute.
    head.alg == "HS256"
        && claims.exp.is_some_and(|end| end >= now - 62.0)
        && claims.nbf.is_none_or(|begin| begin <= now + 62.0)
}

/// A token that is right in every way opens the route. Otherwise the target
/// would find nothing wrong because nobody comes in at all.
fn a_user_comes_in() {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).expect("after 1970").as_secs();
    let claims = format!(r#"{{"sub":"dana","exp":{}}}"#, now + 3600);
    let token = signed(r#"{"alg":"HS256","typ":"JWT"}"#, &claims, SECRET.as_bytes());
    assert!(enters("/orders/1", token.as_bytes()));
}

fuzz_target!(init: a_user_comes_in(), |input: (u8, &str, &str)| {
    let (way, head, claims) = input;
    match way % 4 {
        // Whatever somebody sends.
        0 => assert!(!enters("/orders/1", head.as_bytes())),
        // Right in every way, but with another secret.
        1 => assert!(!enters("/orders/1", signed(head, claims, b"another secret of the same length as ours").as_bytes())),
        // Ours, for a time that is chosen here, with anything else beside it.
        2 => {
            let end = i64::from(way) * 1_000_000_000 / 32;
            let claims = format!(r#"{{"sub":"dana","exp":{end},{claims}}}"#);
            let head = r#"{"alg":"HS256"}"#;
            if enters("/orders/1", signed(head, &claims, SECRET.as_bytes()).as_bytes()) {
                assert!(is_valid(head, &claims), "accepted {claims}");
            }
        }
        // Ours. Then the claims decide.
        _ => {
            if enters("/orders/1", signed(head, claims, SECRET.as_bytes()).as_bytes()) {
                assert!(is_valid(head, claims), "accepted {head} {claims}");
            }
        }
    }
});
