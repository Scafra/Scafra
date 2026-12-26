use std::sync::atomic::Ordering;

use scafra::{
    jobs::{Flow, JobQueue},
    prelude::*,
};
use serde::{Deserialize, Serialize};

use crate::events::Tally;

// [job]
#[derive(Serialize, Deserialize)]
pub struct MakeReport {
    pub customer: i64,
}

#[job(retries = 5, timeout = "10m")]
async fn make_report(work: &MakeReport, tally: Arc<Tally>) -> Result<(), DataError> {
    tally
        .orders
        .fetch_max(work.customer as u64, Ordering::Relaxed);
    Ok(())
}

#[service]
pub struct Reports {
    queue: JobQueue,
}

impl Reports {
    pub async fn order(&self, customer: i64) -> Result<(), DataError> {
        self.queue.add(&MakeReport { customer }).await?;
        Ok(())
    }
}
// [/job]

// [flow]
#[derive(Serialize, Deserialize)]
pub struct TellAccounting;

#[job]
async fn tell_accounting(_: &TellAccounting, tally: Arc<Tally>) {
    tally.orders.fetch_add(1000, Ordering::Relaxed);
}

/// A report for each customer, several at a time, and then one message.
#[post("/reports")]
#[roles("clerk")]
async fn report_all(queue: JobQueue, Json(customers): Json<Vec<i64>>) -> Result<String> {
    let reports = customers
        .into_iter()
        .map(|customer| MakeReport { customer });
    let flow = Flow::new("monthly reports")
        .then_all(reports.collect::<Vec<_>>())
        .then(&TellAccounting);
    Ok(queue.start_flow(flow).await?.to_string())
}
// [/flow]
