//! Codes with six digits from an app on a phone, as the second part of a login.
//!
//! ```ignore
//! let secret = totp::generate();                       // keep it with the user
//! let page = totp::picture(&secret, "Shop", "ada")?;   // the user scans it
//! let step = totp::check(&secret, &form.code, clock.unix_millis() / 1000);
//! ```
//!
//! A code is valid for half a minute and a little more. [`check`] answers with
//! the step that it belongs to. Keep the step with the user, and accept only a
//! higher one the next time, so that nobody can use a code that was seen.

use totp_rs::{Builder, Secret, Totp};

/// Why a code could not be checked.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the second factor cannot be used: {0}")]
pub struct TotpProblem(String);

/// A new secret in base 32, as the user can type it.
pub fn generate() -> String {
    Secret::generate().to_base32()
}

fn open(secret: &str) -> Result<Builder, TotpProblem> {
    let secret = Secret::try_from_base32(secret).map_err(|error| TotpProblem(error.to_string()))?;
    Ok(Builder::new().with_secret(secret))
}

fn build(builder: Builder) -> Result<Totp, TotpProblem> {
    builder
        .build()
        .map_err(|error| TotpProblem(error.to_string()))
}

fn named(secret: &str, issuer: &str, user: &str) -> Result<Totp, TotpProblem> {
    // `:` separates the two in the address.
    let clean = |text: &str| text.replace(':', " ");
    build(
        open(secret)?
            .with_issuer(Some(clean(issuer)))
            .with_account_name(clean(user)),
    )
}

/// The address that the app reads, which starts with `otpauth://`.
pub fn address(secret: &str, issuer: &str, user: &str) -> Result<String, TotpProblem> {
    named(secret, issuer, user)?
        .to_url()
        .map_err(|error| TotpProblem(error.to_string()))
}

/// The address as a picture for `<img src="...">`.
pub fn picture(secret: &str, issuer: &str, user: &str) -> Result<String, TotpProblem> {
    named(secret, issuer, user)?
        .to_qr_base64()
        .map(|png| format!("data:image/png;base64,{png}"))
        .map_err(|error| TotpProblem(error.to_string()))
}

/// The step of a code that is valid at `now`, in seconds since 1970. `None`
/// when the code is wrong.
pub fn check(secret: &str, code: &str, now: i64) -> Option<i64> {
    let code = code.chars().filter(|character| !character.is_whitespace());
    let totp = build(open(secret).ok()?).ok()?;
    let step = totp.check(&code.collect::<String>(), u64::try_from(now).ok()?)?;
    i64::try_from(step).ok()
}

/// The code at a time, for tests.
pub fn code(secret: &str, now: i64) -> Result<String, TotpProblem> {
    let now = u64::try_from(now).map_err(|error| TotpProblem(error.to_string()))?;
    Ok(build(open(secret)?)?.generate(now).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_those_of_the_standard() {
        // RFC 6238, appendix B, with six digits.
        let secret = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
        assert_eq!(code(secret, 59).as_deref(), Ok("287082"));
        assert_eq!(check(secret, "287 082", 59), Some(1));
        assert_eq!(check(secret, "287082", 89), Some(1));
        assert_eq!(check(secret, "287082", 200), None);
        assert_eq!(check(secret, "", 59), None);
        let address = address(secret, "My shop", "ada@example.com").expect("an address");
        assert!(
            address.starts_with("otpauth://totp/My%20shop:ada"),
            "{address}"
        );
        assert!(picture(&generate(), "Shop", "ada").is_ok_and(|picture| picture.len() > 500));
    }
}
