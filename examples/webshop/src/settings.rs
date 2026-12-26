use scafra::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Serialize, Deserialize, Config)]
#[config(prefix = "shop")]
pub struct ShopSettings {
    /// The address that people use, for the links in mail. It is not taken from
    /// the request, because the sender of a request chooses what is there.
    #[config(required)]
    pub url: String,
    pub delivery_cents: i64,
    pub free_delivery_from_cents: i64,
    pub minutes_to_pay: u32,
    pub first_staff_email: Option<String>,
    pub first_staff_password: Option<Secret>,
}

impl ShopSettings {
    pub fn delivery(&self, products_cents: i64) -> i64 {
        if products_cents >= self.free_delivery_from_cents {
            0
        } else {
            self.delivery_cents
        }
    }

    pub fn address(&self, path: &str) -> String {
        format!("{}{path}", self.url.trim_end_matches('/'))
    }
}

/// `129900` becomes `1,299.00 kr.`
pub fn kroner(cents: i64) -> String {
    let whole = (cents / 100).to_string();
    let mut text = String::new();
    for (place, digit) in whole.chars().enumerate() {
        if place > 0 && (whole.len() - place).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    format!("{text}.{:02} kr.", cents % 100)
}

/// Reads `189`, `189.5` or `189,50`.
pub fn read_kroner(text: &str) -> Option<i64> {
    let text = text.trim().replace(',', ".");
    let (whole, part) = text.split_once('.').unwrap_or((&text, ""));
    let is_number = |text: &str| text.bytes().all(|byte| byte.is_ascii_digit());
    if whole.is_empty()
        || whole.len() > 9
        || part.len() > 2
        || !is_number(whole)
        || !is_number(part)
    {
        return None;
    }
    let part = format!("{part:0<2}").parse::<i64>().ok()?;
    Some(whole.parse::<i64>().ok()? * 100 + part)
}

#[cfg(test)]
mod tests {
    use super::{kroner, read_kroner};

    #[test]
    fn money_is_written_and_read() {
        assert_eq!(kroner(129_900), "1,299.00 kr.");
        assert_eq!(kroner(5), "0.05 kr.");
        assert_eq!(kroner(123_456_789), "1,234,567.89 kr.");
        for (text, cents) in [("189", 18900), ("189.5", 18950), (" 189,05 ", 18905)] {
            assert_eq!(read_kroner(text), Some(cents));
        }
        for wrong in ["", "x", "-1", "1.234", "1.2.3", "9999999999"] {
            assert_eq!(read_kroner(wrong), None, "{wrong}");
        }
    }
}
