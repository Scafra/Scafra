use crate::first::Shared;
use scafra::bean;

#[bean]
pub fn shared() -> Shared {
    Shared
}
