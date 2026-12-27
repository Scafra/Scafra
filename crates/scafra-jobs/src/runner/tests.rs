use std::{collections::HashMap, time::UNIX_EPOCH};

use scafra_foundation::clock::TestClock;
use tokio::sync::Semaphore;

use super::*;
use crate::LockError;

const MINUTE: Duration = Duration::from_secs(60);
const HOUR: Duration = Duration::from_secs(3600);

/// 2026-01-01 at midnight.
fn midnight() -> TestClock {
    TestClock::at(UNIX_EPOCH + Duration::from_secs(1_767_225_600))
}

fn hourly(overlap: Overlap, missed: Missed) -> JobSpec {
    JobSpec {
        name: "report".to_owned(),
        schedule: Schedule::cron("0 * * * *", "UTC").expect("a valid schedule"),
        overlap,
        missed,
    }
}

struct Fixture {
    time: TestClock,
    jobs: Jobs,
    runs: Arc<AtomicU64>,
    /// Each run takes one.
    permits: Arc<Semaphore>,
}

impl Fixture {
    fn new(spec: JobSpec, permits: usize) -> Self {
        let time = midnight();
        let jobs = Jobs::new(time.clock(), &Arc::default());
        let runs = Arc::new(AtomicU64::new(0));
        let permits = Arc::new(Semaphore::new(permits));
        let (counter, gate) = (Arc::clone(&runs), Arc::clone(&permits));
        jobs.add(Job::new(spec, move || {
            let (counter, gate) = (Arc::clone(&counter), Arc::clone(&gate));
            Box::pin(async move {
                counter.fetch_add(1, Ordering::SeqCst);
                gate.acquire().await?.forget();
                Ok(())
            })
        }));
        jobs.start();
        Self {
            time,
            jobs,
            runs,
            permits,
        }
    }

    fn runs(&self) -> u64 {
        self.runs.load(Ordering::SeqCst)
    }

    async fn advance(&self, duration: Duration) -> u64 {
        self.jobs.settled().await;
        self.time.advance(duration);
        self.jobs.settled().await;
        self.runs()
    }

    async fn wait_for_runs(&self, runs: u64) {
        while self.runs() < runs {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }
}

#[tokio::test]
async fn a_job_runs_when_the_clock_says_so() {
    let fixture = Fixture::new(hourly(Overlap::Skip, Missed::Once), 100);
    assert_eq!(fixture.advance(59 * MINUTE).await, 0);
    assert_eq!(fixture.advance(MINUTE).await, 1);
    assert_eq!(fixture.advance(HOUR).await, 2);
    let report = &fixture.jobs.report()[0];
    assert_eq!((report.runs, report.failures, report.skipped), (2, 0, 0));
    assert_eq!(report.next, Some(fixture.time.now() + HOUR));
}

#[tokio::test]
async fn missed_runs_follow_the_policy() {
    // Three runs are missed, and the last of them is half an hour late.
    for (missed, runs, skipped) in [
        (Missed::Once, 1, 2),
        (Missed::Skip, 0, 3),
        (Missed::All, 3, 0),
    ] {
        let fixture = Fixture::new(hourly(Overlap::Skip, missed), 100);
        assert_eq!(
            fixture.advance(3 * HOUR + 30 * MINUTE).await,
            runs,
            "{missed:?}"
        );
        assert_eq!(fixture.jobs.report()[0].skipped, skipped, "{missed:?}");
        // The rhythm goes on.
        assert_eq!(fixture.advance(30 * MINUTE).await, runs + 1, "{missed:?}");
    }
}

#[tokio::test]
async fn overlapping_runs_follow_the_policy() {
    // Two runs become due while the first is still working.
    for (overlap, total, skipped) in [
        (Overlap::Skip, 1, 2),
        (Overlap::Queue, 2, 1),
        (Overlap::Parallel, 3, 0),
    ] {
        let fixture = Fixture::new(hourly(overlap, Missed::Once), 0);
        fixture.jobs.settled().await;
        fixture.time.advance(HOUR);
        fixture.wait_for_runs(1).await;
        for run in [2, 3] {
            fixture.time.advance(HOUR);
            if overlap == Overlap::Parallel {
                fixture.wait_for_runs(run).await;
            }
        }
        fixture.permits.add_permits(100);
        fixture.jobs.settled().await;
        assert_eq!(fixture.runs(), total, "{overlap:?}");
        assert_eq!(fixture.jobs.report()[0].skipped, skipped, "{overlap:?}");
        assert_eq!(fixture.advance(HOUR).await, total + 1, "{overlap:?}");
    }
}

#[tokio::test]
async fn rates_count_from_the_start_and_delays_from_the_end() {
    let spec = |schedule| JobSpec {
        schedule,
        ..hourly(Overlap::Skip, Missed::Once)
    };
    // Every run ends 20 minutes after it started.
    for (schedule, minutes) in [(Schedule::Every(HOUR), 40), (Schedule::After(HOUR), 60)] {
        let fixture = Fixture::new(spec(schedule), 0);
        fixture.jobs.settled().await;
        fixture.time.advance(HOUR);
        fixture.wait_for_runs(1).await;
        fixture.time.advance(20 * MINUTE);
        fixture.permits.add_permits(1);
        fixture.jobs.settled().await;
        let next = fixture.jobs.report()[0].next;
        assert_eq!(next, Some(fixture.time.now() + minutes * MINUTE));
    }
}

#[tokio::test]
async fn errors_and_panics_are_reported_and_the_job_goes_on() {
    let time = midnight();
    let jobs = Jobs::new(time.clock(), &Arc::default());
    let runs = Arc::new(AtomicU64::new(0));
    let counter = Arc::clone(&runs);
    jobs.add(Job::new(hourly(Overlap::Skip, Missed::Once), move || {
        let run = counter.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            assert!(run != 1, "no disk");
            if run == 0 {
                return Err("no network".into());
            }
            Ok(())
        })
    }));
    jobs.start();
    for error in ["no network", "panicked: no disk", "panicked: no disk"] {
        jobs.settled().await;
        time.advance(HOUR);
        jobs.settled().await;
        assert_eq!(jobs.report()[0].last_error.as_deref(), Some(error));
    }
    assert_eq!(jobs.report()[0].failures, 2);
    assert_eq!(jobs.run("report").await, Ok(()));
    assert_eq!(
        jobs.run("nothing").await,
        Err(RunError::Unknown("nothing".to_owned()))
    );
}

/// The rules of [`JobLock`] without a database.
#[derive(Default)]
struct SharedLock(Mutex<HashMap<String, (i64, i64, String)>>);

#[async_trait::async_trait]
impl JobLock for SharedLock {
    async fn claim(&self, claim: Claim<'_>) -> Result<bool, LockError> {
        let mut rows = lock(&self.0);
        let row = rows.entry(claim.job.to_owned()).or_default();
        let free = row.0 <= claim.slot && row.1 <= claim.now;
        if free {
            *row = (claim.slot + 1, claim.until(), claim.instance.to_owned());
        }
        Ok(free)
    }

    async fn extend(&self, _claim: Claim<'_>) -> Result<(), LockError> {
        Ok(())
    }

    async fn release(&self, job: &str, _instance: &str, not_before: i64) -> Result<(), LockError> {
        if let Some(row) = lock(&self.0).get_mut(job) {
            row.0 = not_before;
            row.1 = 0;
        }
        Ok(())
    }

    async fn not_before(&self, job: &str) -> Result<Option<i64>, LockError> {
        Ok(lock(&self.0).get(job).map(|row| row.0))
    }
}

fn instance(
    time: &TestClock,
    store: &Arc<SharedLock>,
    spec: JobSpec,
    runs: &Arc<AtomicU64>,
) -> Jobs {
    let jobs = Jobs::new(time.clock(), &Arc::default());
    let counter = Arc::clone(runs);
    let store: Arc<dyn JobLock> = Arc::clone(store) as _;
    jobs.add(
        Job::new(spec, move || {
            counter.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Ok(()) })
        })
        .with_lock(store),
    );
    jobs.start();
    jobs
}

#[tokio::test]
async fn three_instances_share_every_kind_of_schedule() {
    for schedule in [
        Schedule::cron("0 * * * *", "UTC").expect("a valid schedule"),
        Schedule::Every(HOUR),
        Schedule::After(HOUR),
    ] {
        let time = midnight();
        let (store, runs) = (Arc::default(), Arc::default());
        let spec = JobSpec {
            schedule: schedule.clone(),
            ..hourly(Overlap::Skip, Missed::Once)
        };
        let instances = [(); 3].map(|()| instance(&time, &store, spec.clone(), &runs));
        for run in 1..=4 {
            for jobs in &instances {
                jobs.settled().await;
            }
            time.advance(HOUR);
            for jobs in &instances {
                jobs.settled().await;
            }
            assert_eq!(runs.load(Ordering::SeqCst), run, "{schedule}");
        }
    }
}

#[tokio::test]
async fn a_run_that_nobody_was_there_for_is_made_up() {
    let time = midnight();
    let (store, runs) = (Arc::default(), Arc::new(AtomicU64::new(0)));
    let first = instance(&time, &store, hourly(Overlap::Skip, Missed::Once), &runs);
    first.settled().await;
    time.advance(HOUR);
    first.settled().await;
    let Ok(()) = first
        .shutdown(ShutdownReason::Signal, ShutdownPolicy::default())
        .await;
    time.advance(5 * HOUR + 30 * MINUTE);
    assert_eq!(runs.load(Ordering::SeqCst), 1);
    let second = instance(&time, &store, hourly(Overlap::Skip, Missed::Once), &runs);
    second.settled().await;
    assert_eq!(runs.load(Ordering::SeqCst), 2);
}
