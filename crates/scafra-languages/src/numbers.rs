//! Writes numbers as each language does.

use fluent_bundle::{types::FluentNumber, FluentValue};

/// Writes a value of a message, or `None` for what is no number.
pub(crate) type Formatter<M> = fn(&FluentValue<'_>, &M) -> Option<String>;

/// `1,000.5`, `1.000,5`, `1 000,5` or `1000.5`.
pub(crate) fn formatter<M>(language: &str) -> Formatter<M> {
    match language.split(['-', '_']).next().unwrap_or_default() {
        "en" | "ja" | "ko" | "zh" | "he" | "th" => |value, _| number(value, ",", "."),
        "da" | "de" | "nl" | "es" | "it" | "id" | "tr" | "el" | "ro" | "hr" | "sl" => {
            |value, _| number(value, ".", ",")
        }
        // A space that a line does not break at.
        "fr" | "nb" | "nn" | "no" | "sv" | "fi" | "cs" | "sk" | "pl" | "ru" | "uk" | "hu"
        | "bg" => |value, _| number(value, "\u{a0}", ","),
        _ => |_, _| None,
    }
}

fn number(value: &FluentValue<'_>, thousands: &str, decimal: &str) -> Option<String> {
    let FluentValue::Number(number) = value else {
        return None;
    };
    Some(write(number, thousands, decimal))
}

fn write(number: &FluentNumber, thousands: &str, decimal: &str) -> String {
    let plain = number.as_string();
    let (sign, digits) = match plain.strip_prefix('-') {
        Some(digits) => ("-", digits),
        None => ("", plain.as_ref()),
    };
    let (whole, part) = match digits.split_once('.') {
        Some((whole, part)) => (whole, Some(part)),
        None => (digits, None),
    };
    let is_grouped = number.options.use_grouping && whole.bytes().all(|byte| byte.is_ascii_digit());
    let mut text = String::from(sign);
    for (place, digit) in whole.chars().enumerate() {
        if is_grouped && place > 0 && (whole.len() - place) % 3 == 0 {
            text.push_str(thousands);
        }
        text.push(digit);
    }
    if let Some(part) = part {
        text.push_str(decimal);
        text.push_str(part);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_look_as_the_reader_expects() {
        let write = |language: &str, number: f64| {
            formatter::<()>(language)(&FluentValue::from(number), &())
        };
        for (language, number, text) in [
            ("en", 1_234_567.0, "1,234,567"),
            ("da", 1234.5, "1.234,5"),
            ("de-AT", -999.0, "-999"),
            ("sv", -100_000.0, "-100\u{a0}000"),
            ("en-GB", 0.25, "0.25"),
        ] {
            assert_eq!(write(language, number).as_deref(), Some(text), "{language}");
        }
        assert_eq!(write("xx", 1000.0), None);
        assert_eq!(formatter::<()>("en")(&FluentValue::from("1000"), &()), None);
    }
}
