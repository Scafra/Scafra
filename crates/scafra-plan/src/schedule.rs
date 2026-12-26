//! When a job runs.

use std::{
    fmt,
    str::FromStr,
    time::{Duration, SystemTime},
};

use chrono::{DateTime, Utc};
use chrono_tz::Tz;
use croner::{
    parser::{CronParser, FixedTimeRule, Seconds},
    Cron,
};

/// When a job runs.
#[derive(Clone)]
#[non_exhaustive]
pub enum Schedule {
    /// At the times of a cron expression in a time zone.
    Cron {
        /// The expression.
        cron: Box<Cron>,
        /// The time zone that it is in.
        timezone: Tz,
    },
    /// With this time between two starts.
    Every(Duration),
    /// With this time from the end of one run to the start of the next.
    After(Duration),
}

/// Why a schedule cannot be used.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ScheduleError {
    /// The cron expression is not valid.
    #[error("`{0}` is not a cron expression: {1}")]
    Cron(String, String),
    /// There is no time zone with this name.
    #[error("`{0}` is not a time zone, such as `Europe/Copenhagen`")]
    TimeZone(String),
    /// The time between two runs is too short.
    #[error("the time between two runs must be at least one second")]
    TooOften,
}

impl Schedule {
    /// `0 3 * * *` is every day at 03:00. A field for seconds can be put first,
    /// and `@hourly`, `@daily`, `@weekly` and `@monthly` work too.
    ///
    /// When summer time begins, a job in the hour that does not exist runs at
    /// the end of the gap. When it ends, a job in the hour that comes twice
    /// runs once, unless it repeats within the hour, such as `*/15 * * * *`.
    pub fn cron(expression: &str, timezone: &str) -> Result<Self, ScheduleError> {
        let cron = CronParser::builder()
            .seconds(Seconds::Optional)
            .fixed_time_rule(FixedTimeRule::NoWildcard)
            .build()
            .parse(expression)
            .map_err(|error| ScheduleError::Cron(expression.to_owned(), error.to_string()))?;
        let timezone =
            Tz::from_str(timezone).map_err(|_| ScheduleError::TimeZone(timezone.to_owned()))?;
        Ok(Self::Cron {
            cron: Box::new(cron),
            timezone,
        })
    }

    /// Runs this often, from start to start.
    pub fn every(interval: Duration) -> Result<Self, ScheduleError> {
        at_least_a_second(interval).map(Self::Every)
    }

    /// Waits this long after it ended.
    pub fn after(delay: Duration) -> Result<Self, ScheduleError> {
        at_least_a_second(delay).map(Self::After)
    }

    /// The first time after `last`. `None` means never again.
    pub fn next(&self, last: SystemTime) -> Option<SystemTime> {
        match self {
            Self::Cron { cron, timezone } => {
                let last = DateTime::<Utc>::from(last).with_timezone(timezone);
                cron.find_next_occurrence(&last, false)
                    .ok()
                    .map(|next| next.with_timezone(&Utc).into())
            }
            Self::Every(interval) | Self::After(interval) => Some(last + *interval),
        }
    }
}

fn at_least_a_second(duration: Duration) -> Result<Duration, ScheduleError> {
    if duration < Duration::from_secs(1) {
        Err(ScheduleError::TooOften)
    } else {
        Ok(duration)
    }
}

impl fmt::Display for Schedule {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cron { cron, timezone } => {
                write!(formatter, "{} ({timezone})", cron.as_str())
            }
            Self::Every(interval) => write!(formatter, "every {interval:?}"),
            Self::After(delay) => write!(formatter, "{delay:?} after the last run"),
        }
    }
}

impl fmt::Debug for Schedule {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Schedule({self})")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The next runs after `from`, in UTC.
    fn runs(expression: &str, timezone: &str, from: &str, count: usize) -> Vec<String> {
        let schedule = Schedule::cron(expression, timezone).expect("a valid schedule");
        let mut last: SystemTime = DateTime::parse_from_rfc3339(from)
            .expect("a valid time")
            .with_timezone(&Utc)
            .into();
        (0..count)
            .map(|_| {
                last = schedule.next(last).expect("another run");
                DateTime::<Utc>::from(last)
                    .format("%m-%d %H:%M")
                    .to_string()
            })
            .collect()
    }

    #[test]
    fn the_time_zone_decides_the_hour() {
        // Copenhagen is one hour before UTC in winter and two in summer.
        assert_eq!(
            runs("0 3 * * *", "Europe/Copenhagen", "2026-03-27T12:00:00Z", 3),
            ["03-28 02:00", "03-29 01:00", "03-30 01:00"]
        );
        assert_eq!(
            runs("0 3 * * *", "UTC", "2026-03-28T12:00:00Z", 1),
            ["03-29 03:00"]
        );
    }

    #[test]
    fn an_hour_that_does_not_exist_runs_after_the_gap() {
        // 02:30 does not exist on 29 March, when 02:00 becomes 03:00.
        assert_eq!(
            runs("30 2 * * *", "Europe/Copenhagen", "2026-03-28T12:00:00Z", 2),
            ["03-29 01:00", "03-30 00:30"]
        );
    }

    #[test]
    fn an_hour_that_comes_twice_runs_once() {
        // 02:30 comes twice on 25 October, at 00:30 and 01:30 UTC.
        assert_eq!(
            runs(
                "30 2,14 * * *",
                "Europe/Copenhagen",
                "2026-10-24T20:00:00Z",
                3
            ),
            ["10-25 00:30", "10-25 13:30", "10-26 01:30"]
        );
        // One that repeats keeps its rhythm.
        assert_eq!(
            runs(
                "*/30 * * * *",
                "Europe/Copenhagen",
                "2026-10-25T00:10:00Z",
                4
            ),
            ["10-25 00:30", "10-25 01:00", "10-25 01:30", "10-25 02:00"]
        );
    }

    #[test]
    fn mistakes_are_named() {
        assert!(matches!(
            Schedule::cron("61 * * * *", "UTC"),
            Err(ScheduleError::Cron(..))
        ));
        assert!(matches!(
            Schedule::cron("0 3 * * *", "Europe/Kopenhagen"),
            Err(ScheduleError::TimeZone(..))
        ));
        assert_eq!(
            Schedule::every(Duration::ZERO).err(),
            Some(ScheduleError::TooOften)
        );
    }
}
