//! Tokens that were checked a moment ago.
//!
//! A client sends the same token again and again, and it stays as good as it
//! was until it ends. So the signature is checked once.

use std::{
    sync::{Arc, PoisonError, RwLock},
    time::{SystemTime, UNIX_EPOCH},
};

use sha2::{Digest, Sha256};

use crate::authentication::Principal;

/// The token itself is not kept, so nobody can read it in the memory.
type Fingerprint = [u8; 32];

#[derive(Clone)]
pub(crate) struct Checked {
    fingerprint: Fingerprint,
    /// Seconds since 1970, with the time that clocks may differ.
    good_until: u64,
    checked_at: u64,
    pub(crate) principal: Arc<Principal>,
    /// The key that signed it, for a provider that can withdraw its keys.
    #[cfg_attr(not(feature = "jwks"), allow(dead_code))]
    pub(crate) signed_by: Option<Arc<SignedBy>>,
}

#[derive(PartialEq, Eq)]
pub(crate) struct SignedBy {
    pub(crate) kid: String,
    pub(crate) n: String,
    pub(crate) e: String,
}

/// Each token has one place. Another token that needs it takes it, so there
/// are never more than there are places. Only tokens that are good get in.
pub(crate) struct Remembered(Box<[RwLock<Option<Checked>>]>);

impl Remembered {
    pub(crate) fn new(places: usize) -> Self {
        Self((0..places).map(|_| RwLock::default()).collect())
    }

    /// `None` when nothing is remembered.
    pub(crate) fn fingerprint(&self, token: &str) -> Option<Fingerprint> {
        (!self.0.is_empty()).then(|| Sha256::digest(token.as_bytes()).into())
    }

    fn place(&self, fingerprint: &Fingerprint) -> Option<&RwLock<Option<Checked>>> {
        let [a, b, c, d, ..] = *fingerprint;
        let number = u32::from_le_bytes([a, b, c, d]) as usize;
        self.0.get(number.checked_rem(self.0.len())?)
    }

    pub(crate) fn find(&self, fingerprint: &Fingerprint) -> Option<Checked> {
        let place = self.place(fingerprint)?;
        let place = place.read().unwrap_or_else(PoisonError::into_inner);
        let checked = place.as_ref()?;
        let now = now()?;
        // A clock that was set back makes a token new again, so it is checked.
        let is_good = checked.fingerprint == *fingerprint
            && (checked.checked_at..=checked.good_until).contains(&now);
        is_good.then(|| checked.clone())
    }

    pub(crate) fn keep(
        &self,
        fingerprint: Fingerprint,
        good_until: u64,
        principal: &Arc<Principal>,
        signed_by: Option<Arc<SignedBy>>,
    ) {
        let (Some(place), Some(checked_at)) = (self.place(&fingerprint), now()) else {
            return;
        };
        *place.write().unwrap_or_else(PoisonError::into_inner) = Some(Checked {
            fingerprint,
            good_until,
            checked_at,
            principal: Arc::clone(principal),
            signed_by,
        });
    }
}

fn now() -> Option<u64> {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
    Some(since.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_is_remembered_until_it_ends() {
        let remembered = Remembered::new(8);
        let principal = Arc::new(Principal::default());
        let good = remembered.fingerprint("good").expect("a fingerprint");
        assert!(remembered.find(&good).is_none());
        let now = now().expect("a time");
        remembered.keep(good, now + 60, &principal, None);
        let found = remembered.find(&good).expect("it is there");
        assert!(Arc::ptr_eq(&found.principal, &principal));
        assert!(remembered.find(&Sha256::digest("other").into()).is_none());

        remembered.keep(good, now.saturating_sub(1), &principal, None);
        assert!(remembered.find(&good).is_none(), "it has ended");
        assert!(Remembered::new(0).fingerprint("good").is_none());
    }

    #[test]
    fn a_thousand_tokens_need_no_more_places() {
        let remembered = Remembered::new(16);
        let principal = Arc::new(Principal::default());
        for number in 0..1000 {
            let one = remembered.fingerprint(&number.to_string()).expect("one");
            remembered.keep(one, u64::MAX, &principal, None);
            assert!(remembered.find(&one).is_some());
        }
        assert_eq!(remembered.0.len(), 16);
    }
}
