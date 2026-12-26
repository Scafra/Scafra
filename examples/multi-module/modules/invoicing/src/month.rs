use std::{fmt, str::FromStr};

use scafra::data::chrono::{Months, NaiveDate};

/// A month such as `2026-11`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Month(NaiveDate);

impl Month {
    pub fn first_day(self) -> NaiveDate {
        self.0
    }

    pub fn next(self) -> Self {
        Self(self.0 + Months::new(1))
    }
}

impl fmt::Display for Month {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.0.format("%Y-%m"))
    }
}

#[derive(Debug, PartialEq)]
pub struct NotAMonth;

impl fmt::Display for NotAMonth {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("write a month as 2026-11")
    }
}

impl std::error::Error for NotAMonth {}

impl FromStr for Month {
    type Err = NotAMonth;

    fn from_str(text: &str) -> Result<Self, NotAMonth> {
        if text.len() != 7 {
            return Err(NotAMonth);
        }
        let day = NaiveDate::parse_from_str(&format!("{text}-01"), "%Y-%m-%d");
        day.map(Self).map_err(|_| NotAMonth)
    }
}

#[cfg(test)]
mod tests {
    use super::{Month, NotAMonth};

    #[test]
    fn a_month_is_read_and_followed_by_the_next() {
        let december = "2026-12".parse::<Month>().unwrap();
        assert_eq!(december.to_string(), "2026-12");
        assert_eq!(december.next().first_day().to_string(), "2027-01-01");
        for wrong in ["", "2026-13", "2026-1", "november"] {
            assert_eq!(wrong.parse::<Month>(), Err(NotAMonth), "{wrong}");
        }
    }
}
