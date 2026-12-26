//! Passwords of local users.

use std::sync::Arc;

use argon2::{password_hash::PasswordHasher, Algorithm, Argon2, Params, PasswordVerifier, Version};
use base64::{
    alphabet,
    engine::{general_purpose::STANDARD, DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig},
    Engine as _,
};
use pbkdf2::{pbkdf2_hmac, sha2::Sha256, sha2::Sha512};
use tokio::sync::Semaphore;

use crate::PasswordConfig;

/// Makes and checks the hashes of passwords, with the cost in
/// `security.passwords`.
///
/// ```ignore
/// let user = users.find_by_email(&form.email).await?;
/// match passwords.check(&form.password, user.as_ref().map(|user| &*user.password)).await? {
///     PasswordCheck::Wrong => return Ok(wrong_password()),
///     PasswordCheck::Right => {}
///     // The hash is old or from another system. Keep the new one.
///     PasswordCheck::Upgrade(hash) => users.set_password(user.id, &hash).await?,
/// }
/// ```
///
/// New hashes are Argon2id. These are read too, so users can be moved from
/// another system without new passwords: bcrypt (Laravel, Symfony, Spring),
/// PBKDF2 as in Django and ASP.NET Core Identity, and Argon2 from anywhere.
#[derive(Clone)]
pub struct Passwords(Arc<State>);

struct State {
    config: PasswordConfig,
    params: Params,
    /// Every hash uses its memory for a while, so only a few are made at once.
    room: Arc<Semaphore>,
    /// Checked when there is no user, so that the answer takes as long.
    nobody: String,
}

impl std::fmt::Debug for Passwords {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Passwords")
            .field("config", &self.0.config)
            .finish_non_exhaustive()
    }
}

/// The answer of [`Passwords::check`].
#[derive(Clone, PartialEq, Eq)]
#[must_use]
pub enum PasswordCheck {
    /// It is another password.
    Wrong,
    /// It is the password.
    Right,
    /// The password is right. Keep this hash instead of the old one, which is
    /// weaker than `security.passwords` asks for.
    Upgrade(String),
}

impl PasswordCheck {
    /// Whether it is the password.
    pub fn is_right(&self) -> bool {
        !matches!(self, Self::Wrong)
    }
}

impl std::fmt::Debug for PasswordCheck {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Wrong => "Wrong",
            Self::Right => "Right",
            Self::Upgrade(_) => "Upgrade(***)",
        })
    }
}

/// Why a password is not accepted.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum PasswordError {
    /// It has fewer characters than this.
    #[error("use at least {0} characters")]
    TooShort(usize),
    /// It is longer than a password needs to be.
    #[error("use at most {MOST} bytes")]
    TooLong,
    /// It is one of those that everybody tries first.
    #[error("choose a password that is harder to guess")]
    TooSimple,
    /// The hash could not be made or read.
    #[error("the password could not be hashed: {0}")]
    Failed(String),
}

/// More only costs time.
const MOST: usize = 1024;

impl Passwords {
    /// Hashes with these settings.
    pub fn new(config: &PasswordConfig) -> Result<Self, PasswordError> {
        let failed = |error: argon2::Error| PasswordError::Failed(error.to_string());
        let params = Params::new(
            config.memory_kib,
            config.iterations,
            config.parallelism,
            None,
        )
        .map_err(failed)?;
        let nobody = hash("nobody", &params)?;
        let cores = std::thread::available_parallelism().map_or(1, usize::from);
        Ok(Self(Arc::new(State {
            config: config.clone(),
            params,
            room: Arc::new(Semaphore::new(cores)),
            nobody,
        })))
    }

    /// What is wrong with a new password, before it is hashed.
    pub fn problem(&self, password: &str) -> Option<PasswordError> {
        let characters = password.chars().count();
        if characters < self.0.config.min_length {
            return Some(PasswordError::TooShort(self.0.config.min_length));
        }
        if password.len() > MOST {
            return Some(PasswordError::TooLong);
        }
        let mut different = password.to_lowercase().chars().collect::<Vec<_>>();
        different.sort_unstable();
        different.dedup();
        (different.len() < 5).then_some(PasswordError::TooSimple)
    }

    /// The hash of a new password.
    pub async fn hash(&self, password: &str) -> Result<String, PasswordError> {
        if let Some(problem) = self.problem(password) {
            return Err(problem);
        }
        let password = password.to_owned();
        self.work(move |state| hash(&password, &state.params)).await
    }

    /// Compares a password with the hash of a user. Give `None` when there is
    /// no such user: it takes the same time and answers `Wrong`.
    pub async fn check(
        &self,
        password: &str,
        hash: Option<&str>,
    ) -> Result<PasswordCheck, PasswordError> {
        if password.len() > MOST {
            return Ok(PasswordCheck::Wrong);
        }
        let (password, hash) = (password.to_owned(), hash.map(str::to_owned));
        self.work(move |state| {
            let is_right = verify(&password, hash.as_deref().unwrap_or(&state.nobody));
            let Some(hash) = hash.filter(|_| is_right) else {
                return Ok(PasswordCheck::Wrong);
            };
            if state.is_current(&hash) {
                return Ok(PasswordCheck::Right);
            }
            self::hash(&password, &state.params).map(PasswordCheck::Upgrade)
        })
        .await
    }

    async fn work<T: Send + 'static>(
        &self,
        work: impl FnOnce(&State) -> Result<T, PasswordError> + Send + 'static,
    ) -> Result<T, PasswordError> {
        let failed = |error: &dyn std::fmt::Display| PasswordError::Failed(error.to_string());
        let state = Arc::clone(&self.0);
        let room = Arc::clone(&self.0.room)
            .acquire_owned()
            .await
            .map_err(|error| failed(&error))?;
        // The work goes on when the client leaves, so it keeps its room.
        // Otherwise many short calls could fill the memory.
        tokio::task::spawn_blocking(move || {
            let _room = room;
            work(&state)
        })
        .await
        .map_err(|error| failed(&error))?
    }
}

impl State {
    fn is_current(&self, hash: &str) -> bool {
        let Ok(hash) = argon2::PasswordHash::new(hash) else {
            return false;
        };
        hash.algorithm.as_str() == Algorithm::Argon2id.ident().as_str()
            && Params::try_from(&hash).is_ok_and(|params| {
                params.m_cost() >= self.params.m_cost()
                    && params.t_cost() >= self.params.t_cost()
                    && params.p_cost() >= self.params.p_cost()
            })
    }
}

fn hash(password: &str, params: &Params) -> Result<String, PasswordError> {
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params.clone())
        .hash_password(password.as_bytes())
        .map(|hash| hash.to_string())
        .map_err(|error| PasswordError::Failed(error.to_string()))
}

/// A hash that cannot be read fits no password.
fn verify(password: &str, hash: &str) -> bool {
    // Spring writes `{bcrypt}` before the hash.
    let hash = hash
        .strip_prefix('{')
        .and_then(|hash| hash.split_once('}'))
        .map_or(hash, |(_, hash)| hash);
    if hash.starts_with("$argon2") {
        return argon2::PasswordHash::new(hash).is_ok_and(|hash| {
            Argon2::default()
                .verify_password(password.as_bytes(), &hash)
                .is_ok()
        });
    }
    if hash.starts_with("$2") {
        return bcrypt::verify(password, hash).unwrap_or(false);
    }
    if let Some(rest) = hash.strip_prefix("pbkdf2_sha256$") {
        return django(password, rest).unwrap_or(false);
    }
    if let Some(rest) = hash.strip_prefix("$pbkdf2-") {
        return pbkdf2_phc(password, rest).unwrap_or(false);
    }
    aspnet(password, hash).unwrap_or(false)
}

/// A hash from elsewhere cannot make the application work for hours.
const MOST_ROUNDS: u32 = 10_000_000;

fn same_pbkdf2(password: &str, salt: &[u8], rounds: u32, sha512: bool, expected: &[u8]) -> bool {
    if !(1..=MOST_ROUNDS).contains(&rounds) || !(16..=64).contains(&expected.len()) {
        return false;
    }
    let mut output = vec![0u8; expected.len()];
    if sha512 {
        pbkdf2_hmac::<Sha512>(password.as_bytes(), salt, rounds, &mut output);
    } else {
        pbkdf2_hmac::<Sha256>(password.as_bytes(), salt, rounds, &mut output);
    }
    let text = |bytes: &[u8]| STANDARD.encode(bytes);
    scafra_foundation::same_secret(&text(&output), &text(expected))
}

/// `<rounds>$<salt>$<hash>`
fn django(password: &str, rest: &str) -> Option<bool> {
    let mut parts = rest.splitn(3, '$');
    let (rounds, salt, hash) = (parts.next()?, parts.next()?, parts.next()?);
    let expected = STANDARD.decode(hash).ok()?;
    Some(same_pbkdf2(
        password,
        salt.as_bytes(),
        rounds.parse().ok()?,
        false,
        &expected,
    ))
}

/// `sha256$i=600000,l=32$<salt>$<hash>`, or with `600000` alone as Python's
/// passlib writes it.
fn pbkdf2_phc(password: &str, rest: &str) -> Option<bool> {
    const ANY_PADDING: GeneralPurpose = GeneralPurpose::new(
        &alphabet::STANDARD,
        GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
    );
    let mut parts = rest.splitn(4, '$');
    let (algorithm, cost, salt, hash) =
        (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    let sha512 = match algorithm {
        "sha256" => false,
        "sha512" => true,
        _ => return None,
    };
    let rounds = cost
        .split(',')
        .find_map(|part| part.strip_prefix("i="))
        .unwrap_or(cost);
    // passlib writes `.` for `+`.
    let decode = |text: &str| ANY_PADDING.decode(text.replace('.', "+")).ok();
    Some(same_pbkdf2(
        password,
        &decode(salt)?,
        rounds.parse().ok()?,
        sha512,
        &decode(hash)?,
    ))
}

/// Version 3 of ASP.NET Core Identity: a byte `1`, the algorithm, the rounds
/// and the length of the salt as big-endian numbers, the salt and the hash.
fn aspnet(password: &str, hash: &str) -> Option<bool> {
    let bytes = STANDARD.decode(hash).ok()?;
    let (version, rest) = bytes.split_first()?;
    let mut rest = rest;
    let mut number = || {
        let (number, tail) = rest.split_first_chunk::<4>()?;
        rest = tail;
        Some(u32::from_be_bytes(*number))
    };
    let (algorithm, rounds, length) = (number()?, number()?, number()?);
    let (salt, expected) = rest.split_at_checked(usize::try_from(length).ok()?)?;
    let sha512 = match algorithm {
        1 => false,
        2 => true,
        _ => return None,
    };
    (*version == 1).then(|| same_pbkdf2(password, salt, rounds, sha512, expected))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_client_that_leaves_does_not_make_room() {
        let passwords = Passwords::new(&cheap(1)).unwrap();
        let all = passwords.0.room.available_permits();
        let (stop, stopped) = std::sync::mpsc::channel::<()>();
        let work = passwords.work(move |_| {
            stopped.recv().ok();
            Ok(())
        });
        // The client leaves while the thread still works.
        let short = std::time::Duration::from_millis(20);
        assert!(tokio::time::timeout(short, work).await.is_err());
        assert_eq!(passwords.0.room.available_permits(), all - 1);
        drop(stop);
        while passwords.0.room.available_permits() < all {
            tokio::task::yield_now().await;
        }
    }

    fn cheap(iterations: u32) -> PasswordConfig {
        PasswordConfig {
            memory_kib: 8 * 1024,
            iterations,
            ..PasswordConfig::default()
        }
    }

    #[tokio::test]
    async fn a_higher_cost_gives_a_new_hash_at_the_next_login() {
        let old = Passwords::new(&cheap(1)).expect("a hasher");
        let hash = old.hash("correct horse").await.expect("a hash");
        assert!(hash.starts_with("$argon2id$v=19$m=8192,t=1,p=1$"), "{hash}");
        let check = |passwords: Passwords, password: &'static str, hash: Option<String>| async move {
            passwords
                .check(password, hash.as_deref())
                .await
                .expect("a check")
        };
        assert_eq!(
            check(old.clone(), "correct horse", Some(hash.clone())).await,
            PasswordCheck::Right
        );
        assert_eq!(
            check(old.clone(), "wrong horse", Some(hash.clone())).await,
            PasswordCheck::Wrong
        );
        assert_eq!(
            check(old.clone(), "nobody", None).await,
            PasswordCheck::Wrong
        );

        let new = Passwords::new(&cheap(2)).expect("a hasher");
        let PasswordCheck::Upgrade(upgraded) =
            check(new.clone(), "correct horse", Some(hash)).await
        else {
            panic!("the cost was raised");
        };
        assert_eq!(
            check(new, "correct horse", Some(upgraded.clone())).await,
            PasswordCheck::Right
        );
        // A stronger hash is not made weaker.
        assert_eq!(
            check(old, "correct horse", Some(upgraded)).await,
            PasswordCheck::Right
        );
    }

    #[tokio::test]
    async fn hashes_from_other_systems_are_read_and_replaced() {
        let passwords = Passwords::new(&cheap(1)).expect("a hasher");
        for (system, hash) in [
            (
                "bcrypt",
                "$2b$04$wNxTVsAcvBHUnS2uHji2aOA2UFCe0GnoM9ZTEwZxKJNmn6tM/cV6S",
            ),
            (
                "Laravel",
                "$2y$04$wNxTVsAcvBHUnS2uHji2aOA2UFCe0GnoM9ZTEwZxKJNmn6tM/cV6S",
            ),
            (
                "Spring",
                "{bcrypt}$2a$04$wNxTVsAcvBHUnS2uHji2aOA2UFCe0GnoM9ZTEwZxKJNmn6tM/cV6S",
            ),
            (
                "Django",
                "pbkdf2_sha256$1000$9PZ5bbqTnq$SCCqNx/g8X8j8Xyzbn2jrxq9XKfrxKnYhVG8m2T9d5k=",
            ),
            (
                "PHC",
                "$pbkdf2-sha512$i=1000,l=32$6TqY4bG7d8ObS77mK2Hpdw$ckio6NqjOUaZmlQG9WE1kRLRwBu60MXa0uTFQ10LVp8",
            ),
            (
                "passlib",
                "$pbkdf2-sha256$1000$6TqY4bG7d8ObS77mK2Hpdw$o7eywQf41Vb4E9n93JFGd/6T5TDG2SMgoIi2sah5oJM",
            ),
            (
                "ASP.NET Core sha256",
                "AQAAAAEAAAPoAAAAEOk6mOGxu3fDm0u+5ith6Xejt7LBB/jVVvgT2f3ckUZ3/pPlMMbZIyCgiLaxqHmgkw==",
            ),
            (
                "ASP.NET Core sha512",
                "AQAAAAIAAAPoAAAAEOk6mOGxu3fDm0u+5ith6XdySKjo2qM5RpmaVAb1YTWREtHAG7rQxdrS5MVDXQtWnw==",
            ),
        ] {
            let right = passwords.check("correct horse", Some(hash)).await;
            assert!(
                matches!(right, Ok(PasswordCheck::Upgrade(ref new)) if new.starts_with("$argon2id$")),
                "{system}: {right:?}"
            );
            let wrong = passwords.check("wrong horse", Some(hash)).await;
            assert_eq!(wrong, Ok(PasswordCheck::Wrong), "{system}");
        }
        for broken in [
            "",
            "$2y$",
            "AQAAAA==",
            "$argon2id$",
            "pbkdf2_sha256$0$a$b",
            "{noop}secret",
        ] {
            let check = passwords.check("secret", Some(broken)).await;
            assert_eq!(check, Ok(PasswordCheck::Wrong), "{broken}");
        }
    }

    #[test]
    fn weak_passwords_are_refused() {
        let passwords = Passwords::new(&cheap(1)).expect("a hasher");
        assert_eq!(
            passwords.problem("short"),
            Some(PasswordError::TooShort(10))
        );
        assert_eq!(
            passwords.problem("aaaaaaaaaaaa"),
            Some(PasswordError::TooSimple)
        );
        assert_eq!(
            passwords.problem(&"abcdef".repeat(300)),
            Some(PasswordError::TooLong)
        );
        assert_eq!(passwords.problem("correct horse"), None);
    }
}
