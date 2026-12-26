//! Secrets that the application makes itself.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use sha2::{Digest, Sha256};

/// The system has no random numbers, which should never happen.
#[derive(Debug, thiserror::Error)]
#[error("the system gave no random numbers: {0}")]
pub struct NoRandomness(getrandom::Error);

/// A secret with 256 random bits, such as for the link in a mail. It can be
/// part of an address.
///
/// Keep only its [`fingerprint`], so that nobody who reads the database can use
/// it.
pub fn generate() -> Result<String, NoRandomness> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(NoRandomness)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// Finds a secret again without keeping it: SHA-256 as 64 hexadecimal digits.
///
/// This is for secrets from [`generate`]. A password can be guessed, so it
/// needs [`Passwords`](crate::Passwords).
pub fn fingerprint(secret: &str) -> String {
    Sha256::digest(secret.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn secrets_are_long_and_different() {
        let (first, second) = (super::generate(), super::generate());
        let (first, second) = (first.expect("a secret"), second.expect("a secret"));
        assert_eq!(first.len(), 43);
        assert_ne!(first, second);
        assert_eq!(
            super::fingerprint("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
