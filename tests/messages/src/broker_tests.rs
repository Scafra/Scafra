use std::time::{Duration, Instant};

use scafra::test::TestApp;
use scafra_messaging::{KeptMessages, Messages};

use crate::tests::{order, reserved, seen};

/// Tests with a real server wait for it, and not for a time.
macro_rules! eventually {
    ($condition:expr) => {
        let started = Instant::now();
        while !$condition {
            assert!(
                started.elapsed() < Duration::from_secs(30),
                "never true: {}",
                stringify!($condition)
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
}

#[scafra::test(config("messaging.memory" = false))]
async fn the_example_works_with_a_real_server(app: TestApp) {
    let report = app.shared::<Messages>();
    let mut last = 0;
    for amount in 0..6 {
        last = order(&app, "pen", amount).await;
        order(&app, "ink", amount).await;
    }
    // Two handlers read the same orders, each at its own pace.
    eventually!(
        reserved(&app, last).await == 1
            && seen(&app).await.counted == 12
            && seen(&app).await.calls == 12
    );
    let amounts = seen(&app).await.amounts;
    assert_eq!(amounts["pen"], [0, 1, 2, 3, 4, 5]);
    assert_eq!(amounts["ink"], [0, 1, 2, 3, 4, 5]);
    assert_eq!(seen(&app).await.calls, 12);

    // Three attempts, and then it does not stand in the way.
    order(&app, "broken", 1).await;
    let after = order(&app, "pen", 6).await;
    let dead = || app.shared::<KeptMessages>().dead();
    eventually!(reserved(&app, after).await == 1 && dead().len() == 1);
    assert_eq!(dead()[0].headers["scafra-dead-attempts"], "3");
    assert_eq!(seen(&app).await.calls, 12 + 4);

    // The same message again, as after a crash.
    let mut same = app.shared::<KeptMessages>().all().remove(0);
    let first = same.topic.find("orders.placed").unwrap();
    same.topic.drain(..first);
    // A server that knows the id drops it, so it gets another way in.
    report.send_envelope(same).await.unwrap();
    let last = order(&app, "last", 1).await;
    eventually!(reserved(&app, last).await == 1);
    assert_eq!(seen(&app).await.calls, 17);
    assert!(report.consumers().iter().all(|consumer| consumer.connected));
}
