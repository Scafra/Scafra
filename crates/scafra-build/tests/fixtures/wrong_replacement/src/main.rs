use scafra::{prelude::*, test::TestApp};

pub trait Clock: Send + Sync {
    fn now(&self) -> u64;
}

#[service]
pub struct SystemClock {}

impl Clock for SystemClock {
    fn now(&self) -> u64 {
        1
    }
}

#[public]
#[get("/now")]
async fn now(clock: Arc<dyn Clock>) -> String {
    clock.now().to_string()
}

#[scafra::main]
async fn main() {}

/// Nothing in the application needs a `String`.
fn not_a_clock() -> String {
    "noon".to_owned()
}

#[scafra::test(replace(not_a_clock))]
async fn a_replacement_has_to_fit(app: TestApp) {
    app.get("/now").await.assert_status(200);
}
