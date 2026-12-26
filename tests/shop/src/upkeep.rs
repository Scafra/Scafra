//! Work that is done by the clock.

use std::sync::atomic::{AtomicU32, Ordering};

use scafra::prelude::*;

/// Counts what the jobs did.
#[service]
pub struct Upkeep {
    #[state]
    pub nights: AtomicU32,
    #[state]
    pub refreshes: AtomicU32,
    #[state]
    pub hidden: AtomicU32,
}

#[scheduled(cron = "0 3 * * *", timezone = "Europe/Copenhagen", lock)]
async fn close_the_day(upkeep: Arc<Upkeep>, db: Db) -> Result<(), DataError> {
    db.statement("select 1").fetch_all().await?;
    upkeep.nights.fetch_add(1, Ordering::SeqCst);
    Ok(())
}

#[scheduled(every = "1h", name = "refresh")]
async fn refresh_the_prices(upkeep: Arc<Upkeep>) {
    upkeep.refreshes.fetch_add(1, Ordering::SeqCst);
}

#[scheduled(delay = "10m", when = "import.enabled")]
async fn import(upkeep: Arc<Upkeep>) {
    upkeep.hidden.fetch_add(1, Ordering::SeqCst);
}

#[get("/upkeep")]
async fn upkeep(upkeep: Arc<Upkeep>, jobs: Jobs) -> Json<(u32, u32, u32, Vec<String>)> {
    let count = |number: &AtomicU32| number.load(Ordering::SeqCst);
    Json((
        count(&upkeep.nights),
        count(&upkeep.refreshes),
        count(&upkeep.hidden),
        jobs.report()
            .into_iter()
            .map(|job| format!("{}: {}", job.name, job.schedule))
            .collect(),
    ))
}
