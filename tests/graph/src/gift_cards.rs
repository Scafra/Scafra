use scafra::prelude::*;

use crate::payments::PaymentMethod;

/// Not in the program unless the feature is selected.
#[service(order = 5)]
pub struct GiftCard;

impl PaymentMethod for GiftCard {
    fn name(&self) -> &'static str {
        "gift card"
    }
}
