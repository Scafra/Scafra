//! The time of the application, which tests decide.

use std::{
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use tokio::sync::watch;

/// What time it is. Inject it as `Clock`, and ask it instead of
/// `SystemTime::now()`, so tests do not have to wait.
#[derive(Clone, Default)]
pub struct Clock(Option<Arc<Controlled>>);

struct Controlled {
    now: watch::Sender<SystemTime>,
    /// Keeps two changes apart.
    changing: Mutex<()>,
}

impl std::fmt::Debug for Clock {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Clock")
            .field("now", &self.now())
            .field("controlled", &self.0.is_some())
            .finish()
    }
}

/// Moves a [`Clock`] that stands still.
#[derive(Debug, Clone)]
pub struct TestClock(Clock);

impl Clock {
    /// The time of the computer.
    pub fn system() -> Self {
        Self(None)
    }

    /// The time now. A test decides it.
    pub fn now(&self) -> SystemTime {
        match &self.0 {
            None => SystemTime::now(),
            Some(controlled) => *controlled.now.borrow(),
        }
    }

    /// Milliseconds since 1970 in UTC.
    pub fn unix_millis(&self) -> i64 {
        millis(self.now())
    }

    /// Waits until `time`, which can have passed already.
    pub async fn sleep_until(&self, time: SystemTime) {
        match &self.0 {
            None => {
                // A computer that slept, or whose clock was set, is checked again.
                while let Ok(left) = time.duration_since(SystemTime::now()) {
                    if left.is_zero() {
                        return;
                    }
                    tokio::time::sleep(left.min(Duration::from_secs(30))).await;
                }
            }
            Some(controlled) => {
                let mut now = controlled.now.subscribe();
                // The sender lives as long as `self`.
                let _ = now.wait_for(|now| *now >= time).await;
            }
        }
    }

    /// Waits by this clock, so a test does not wait at all.
    pub async fn sleep(&self, duration: Duration) {
        self.sleep_until(self.now() + duration).await;
    }
}

impl TestClock {
    /// A clock that shows the present time and stands still.
    pub fn new() -> Self {
        // Whole milliseconds, because that is what databases keep.
        let now = u64::try_from(millis(SystemTime::now())).unwrap_or_default();
        Self::at(UNIX_EPOCH + Duration::from_millis(now))
    }

    /// A clock that stands still at this time.
    pub fn at(time: SystemTime) -> Self {
        Self(Clock(Some(Arc::new(Controlled {
            now: watch::Sender::new(time),
            changing: Mutex::default(),
        }))))
    }

    /// The clock to give to the code that is tested.
    pub fn clock(&self) -> Clock {
        self.0.clone()
    }

    /// The time that the clock shows.
    pub fn now(&self) -> SystemTime {
        self.0.now()
    }

    /// Moves the time and wakes everyone who waited for it.
    pub fn advance(&self, duration: Duration) {
        self.change(|now| now + duration);
    }

    /// Sets the time, also to one that has passed.
    pub fn set(&self, time: SystemTime) {
        self.change(|_| time);
    }

    fn change(&self, change: impl FnOnce(SystemTime) -> SystemTime) {
        if let Some(controlled) = &self.0 .0 {
            let _changing = controlled
                .changing
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let now = *controlled.now.borrow();
            controlled.now.send_replace(change(now));
        }
    }
}

impl Default for TestClock {
    fn default() -> Self {
        Self::new()
    }
}

/// Milliseconds since 1970 in UTC.
pub fn millis(time: SystemTime) -> i64 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(after) => i64::try_from(after.as_millis()).unwrap_or(i64::MAX),
        Err(before) => i64::try_from(before.duration().as_millis()).map_or(i64::MIN, |time| -time),
    }
}

/// The time that [`millis`] came from.
pub fn from_millis(millis: i64) -> SystemTime {
    let distance = Duration::from_millis(millis.unsigned_abs());
    if millis < 0 {
        UNIX_EPOCH - distance
    } else {
        UNIX_EPOCH + distance
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn waiting_ends_when_the_test_moves_the_time() {
        let test = TestClock::new();
        let clock = test.clock();
        let start = clock.now();
        let hour = Duration::from_secs(3600);
        let waiting = tokio::spawn(async move {
            clock.sleep(hour).await;
            clock.now()
        });
        tokio::task::yield_now().await;
        test.advance(hour / 2);
        tokio::task::yield_now().await;
        assert!(!waiting.is_finished());
        test.advance(hour);
        assert_eq!(waiting.await.ok(), Some(start + hour + hour / 2));
    }

    #[test]
    fn times_survive_milliseconds() {
        for time in [0, 1_700_000_000_123, -5] {
            assert_eq!(millis(from_millis(time)), time);
        }
    }
}
