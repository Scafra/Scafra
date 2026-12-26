use scafra_macros::scheduled;

#[scheduled(cron = "61 * * * *")]
async fn wrong_minute() {}

#[scheduled(cron = "0 3 * * *", timezone = "Europe/Kopenhagen")]
async fn wrong_zone() {}

#[scheduled]
async fn never() {}

#[scheduled(every = "10ms")]
async fn too_often() {}

fn main() {}
