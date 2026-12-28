use std::{sync::atomic::Ordering, time::Duration};

use scafra::{
    jobs::{JobId, JobQueue},
    test::TestApp,
};
use scafra_client::{FakeHttp, Reply};
use scafra_messaging::{Envelope, KeptMessages, Messages};
use serde_json::json;

use crate::{
    shop::{Order, OrderPlaced},
    stock::HANDLED,
    warehouse::{Summary, SLOW_DONE, SLOW_STARTED},
};

pub async fn order(app: &TestApp, item: &str, amount: i64) -> i64 {
    let order = json!({ "item": item, "amount": amount });
    let answer = app.post("/orders").json(&order).await;
    answer.json::<Order>().id.0
}

pub async fn seen(app: &TestApp) -> Summary {
    app.get("/seen").await.json()
}

pub async fn reserved(app: &TestApp, order: i64) -> i64 {
    app.get(&format!("/reservations/{order}")).await.json()
}

#[scafra::test]
async fn a_message_reaches_every_group(app: TestApp) {
    let id = order(&app, "pen", 3).await;
    app.settle().await;
    assert_eq!(reserved(&app, id).await, 1);
    let sent = app.shared::<KeptMessages>().sent::<OrderPlaced>();
    assert_eq!(sent.len(), 1);
    assert_eq!((sent[0].id.0, sent[0].amount), (id, 3));
    assert_eq!(seen(&app).await.counted, 1);
}

#[scafra::test]
async fn an_order_that_is_undone_sends_nothing(app: TestApp) {
    let order = json!({ "item": "pen", "amount": -1 });
    app.post("/orders").json(&order).await.assert_status(500);
    app.settle().await;
    assert!(app.shared::<KeptMessages>().all().is_empty());
}

#[scafra::test]
async fn a_message_that_fails_is_tried_again_and_then_put_aside(app: TestApp) {
    let dead = || app.shared::<KeptMessages>().dead();

    let second = order(&app, "second", 1).await;
    app.settle().await;
    assert_eq!(
        (seen(&app).await.calls, reserved(&app, second).await),
        (2, 1)
    );
    assert!(dead().is_empty());

    // Twice more after the first time.
    let broken = order(&app, "broken", 1).await;
    let after = order(&app, "pen", 1).await;
    app.settle().await;
    assert_eq!(seen(&app).await.calls, 2 + 3 + 1);
    assert_eq!(reserved(&app, broken).await, 0);
    assert_eq!(reserved(&app, after).await, 1);
    let letters = dead();
    assert_eq!(letters.len(), 1);
    assert_eq!(letters[0].topic, "orders.placed.messages.reserve.dead");
    assert_eq!(
        letters[0].headers["scafra-dead-reason"],
        "the shelf is broken"
    );
    assert_eq!(letters[0].headers["scafra-dead-attempts"], "3");

    // Trying again does not help here.
    order(&app, "nothing", 1).await;
    app.settle().await;
    assert_eq!((seen(&app).await.calls, dead().len()), (7, 2));

    order(&app, "bomb", 1).await;
    app.settle().await;
    let letters = dead();
    assert_eq!(seen(&app).await.calls, 10);
    assert!(letters[2].headers["scafra-dead-reason"].contains("panicked"));
}

#[scafra::test]
async fn a_message_that_comes_twice_is_handled_once(app: TestApp) {
    // What the function did is undone when it fails.
    app.post("/fail-after").await.assert_status(200);
    let id = order(&app, "pen", 1).await;
    app.settle().await;
    assert_eq!(seen(&app).await.calls, 2);
    assert_eq!(reserved(&app, id).await, 1);

    let same = app.shared::<KeptMessages>().all().remove(0);
    let messages = app.shared::<Messages>();
    messages.send_envelope(same.clone()).await.unwrap();
    app.settle().await;
    assert_eq!(seen(&app).await.calls, 2);
    assert_eq!(reserved(&app, id).await, 1);
    // The other function did not ask for it.
    assert_eq!(seen(&app).await.counted, 2);
}

#[scafra::test]
async fn messages_with_the_same_key_stay_in_order(app: TestApp) {
    for amount in 0..6 {
        order(&app, "pen", amount).await;
        order(&app, "ink", amount).await;
    }
    app.settle().await;
    let amounts = seen(&app).await.amounts;
    assert_eq!(amounts["pen"], [0, 1, 2, 3, 4, 5]);
    assert_eq!(amounts["ink"], [0, 1, 2, 3, 4, 5]);
}

#[scafra::test]
async fn text_that_is_no_message_is_put_aside_at_once(app: TestApp) {
    let messages = app.shared::<Messages>();
    let envelope = Envelope::new("orders.placed", b"{\"id\": \"x\"}".to_vec());
    messages.send_envelope(envelope).await.unwrap();
    app.settle().await;
    let dead = app.shared::<KeptMessages>().dead();
    // One for each group.
    assert_eq!(dead.len(), 2);
    let report = messages.consumers();
    assert!(report
        .iter()
        .filter(|consumer| consumer.topic == "orders.placed")
        .all(|consumer| consumer.dead == 1 && consumer.failures == 1));
}

#[scafra::test(config("messaging.consumers.reserv.concurrency" = 2))]
#[should_panic(expected = "there is no such function; the functions are ask_stock, count_orders, reserve")]
async fn a_name_that_does_not_exist_stops_the_start(app: TestApp) {
    drop(app);
}

#[scafra::test]
async fn what_nobody_finished_is_not_confirmed_at_the_end(app: TestApp) {
    for _ in 0..3 {
        // One key, so they wait for each other.
        order(&app, "slow", 1).await;
    }
    while SLOW_STARTED.load(Ordering::SeqCst) == 0 {
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    let messages = app.shared::<Messages>();
    app.stop().await;
    // The first one could finish, and the others wait for another instance.
    assert_eq!(SLOW_STARTED.load(Ordering::SeqCst), 1);
    assert_eq!(SLOW_DONE.load(Ordering::SeqCst), 1);
    let report = messages.consumers();
    let reserve = report.iter().find(|consumer| consumer.name == "reserve");
    assert_eq!(reserve.map(|reserve| reserve.handled), Some(1));
}

#[scafra::test]
async fn work_in_the_queue_is_done_later_and_again(app: TestApp) {
    let print = |paper: &str, wait: u64| {
        let work = json!({ "paper": paper, "wait_seconds": wait });
        let request = app.post("/print").json(&work);
        async move { JobId(request.await.text()) }
    };
    let queue = app.shared::<JobQueue>();
    let calls = || async { seen(&app).await.calls };

    print("letter", 0).await;
    print("tomorrow", 86_400).await;
    app.settle().await;
    assert_eq!(calls().await, 1);
    app.advance(Duration::from_secs(86_400)).await;
    app.settle().await;
    assert_eq!(calls().await, 2);
    assert_eq!(queue.counts().await.unwrap(), Default::default());

    let torn = print("torn", 0).await;
    let endless = print("endless", 0).await;
    app.settle().await;
    app.advance(Duration::from_secs(5)).await;
    app.settle().await;
    assert_eq!(calls().await, 6);
    let error = |id| {
        let queue = queue.clone();
        async move { queue.find(&id).await.unwrap().unwrap().last_error }
    };
    assert_eq!(error(torn).await.as_deref(), Some("the paper is torn"));
    let endless = error(endless).await.unwrap();
    assert!(endless.contains("longer than 200ms"), "{endless}");
}

#[scafra::test]
async fn a_message_waits_while_a_circuit_is_open_and_other_keys_go_on(app: TestApp) {
    let http = app.shared::<FakeHttp>();
    // The first call opens the circuit, and the next one closes it again.
    http.answer("stock", "GET /stock/pen", Reply::status(503));
    http.answer("stock", "GET /stock/pen", Reply::json(&5));
    let handled = || HANDLED.lock().unwrap().clone();
    let ask = |item: &str, number: u32| {
        let asked = json!({ "item": item, "number": number });
        app.post("/stock").json(&asked)
    };
    ask("pen", 1).await.assert_status(200);
    // More with the same key than there are places for one function.
    ask("pen", 2).await.assert_status(200);
    ask("pen", 3).await.assert_status(200);
    ask("local", 1).await.assert_status(200);
    let started = std::time::Instant::now();
    while handled().is_empty() {
        assert!(started.elapsed() < Duration::from_secs(10), "nothing was handled");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // Long enough for every attempt there would be without waiting.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(handled(), [("local".to_owned(), 1)]);
    assert!(app.shared::<KeptMessages>().dead().is_empty());
    assert_eq!(http.sent("stock").len(), 1);

    app.advance(Duration::from_secs(61)).await;
    let started = std::time::Instant::now();
    while handled().len() < 4 {
        assert!(started.elapsed() < Duration::from_secs(20), "{:?}", handled());
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let pen = |number| ("pen".to_owned(), number);
    assert_eq!(handled(), [("local".to_owned(), 1), pen(1), pen(2), pen(3)]);
    assert!(app.shared::<KeptMessages>().dead().is_empty());
    assert_eq!(http.sent("stock").len(), 4);
    // The last one is confirmed after the function returned.
    app.settle().await;
    let report = app.shared::<Messages>().consumers();
    let asking = report.iter().find(|consumer| consumer.name == "ask_stock");
    let counts = asking.map(|consumer| (consumer.handled, consumer.dead));
    assert_eq!(counts, Some((4, 0)));
}

#[scafra::test(config("messaging.circuit_wait" = false))]
async fn an_open_circuit_uses_attempts_when_the_configuration_says_so(app: TestApp) {
    let http = app.shared::<FakeHttp>();
    http.answer("stock", "GET /stock/ink", Reply::status(503));
    let asked = json!({ "item": "ink", "number": 1 });
    app.post("/stock").json(&asked).await.assert_status(200);
    app.settle().await;
    let dead = app.shared::<KeptMessages>().dead();
    assert_eq!(dead.len(), 1);
    assert_eq!(dead[0].headers["scafra-dead-attempts"], "4");
    assert!(dead[0].headers["scafra-dead-reason"].contains("not called for a while"));
    assert_eq!(http.sent("stock").len(), 1);
}

#[scafra::test(config("messaging.memory_held" = 0))]
#[should_panic(expected = "messaging.memory_held: write a number from 1 to 9000")]
async fn a_limit_of_no_messages_in_memory_stops_the_start(app: TestApp) {
    drop(app);
}
