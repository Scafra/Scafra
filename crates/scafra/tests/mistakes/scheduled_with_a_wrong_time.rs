use scafra::prelude::*;

#[scheduled(cron = "61 * * * *")]
async fn clean() {}

fn main() {}
