//! Without a broker, messages are kept in the memory of the process. The outbox
//! keeps each of them until every function has handled it, so a message that a
//! process did not finish is handled after the next start.
#![cfg(not(any(feature = "kafka", feature = "nats", feature = "amqp")))]

use std::{
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use scafra::{
    data::sqlx::{self, Executor, Row},
    extension::Container,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

struct Service {
    database: String,
    port: u16,
    process: Child,
}

impl Service {
    async fn start(database: &str) -> Self {
        let port = free_port();
        let service = Self {
            database: database.to_owned(),
            port,
            process: spawn(database, port),
        };
        service.ready().await;
        service
    }

    async fn ready(&self) {
        let started = Instant::now();
        while ask(self.port, "GET", "/seen", "").await.is_none() {
            assert!(started.elapsed() < Duration::from_secs(20), "it does not start");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Waits until the function `reserve` has been called this often.
    async fn reserve_called(&self, times: u64) {
        let started = Instant::now();
        while self.seen("calls").await < times {
            assert!(started.elapsed() < Duration::from_secs(20), "never called");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    /// A number from `/seen`, in this process.
    async fn seen(&self, field: &str) -> u64 {
        let Some((200, body)) = ask(self.port, "GET", "/seen", "").await else {
            return 0;
        };
        let summary: serde_json::Value = serde_json::from_str(&body).unwrap();
        summary[field].as_u64().unwrap()
    }

    async fn order(&self, item: &str, amount: i64) {
        let body = format!("{{\"item\": \"{item}\", \"amount\": {amount}}}");
        let answer = ask(self.port, "POST", "/orders", &body).await;
        assert_eq!(answer.map(|(status, _)| status), Some(200));
    }

    /// As when the power goes: nothing in the process can react.
    fn crash(&mut self) {
        self.process.kill().unwrap();
        self.process.wait().unwrap();
    }

    /// As `kubectl delete pod`: what has begun may finish.
    fn terminate(&mut self) {
        let status = Command::new("kill")
            .args(["-TERM", &self.process.id().to_string()])
            .status()
            .unwrap();
        assert!(status.success());
        let started = Instant::now();
        while self.process.try_wait().unwrap().is_none() {
            assert!(started.elapsed() < Duration::from_secs(20), "it does not stop");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    async fn restart(&mut self) {
        self.process = spawn(&self.database, self.port);
        self.ready().await;
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

fn spawn(database: &str, port: u16) -> Child {
    // No broker: the messages stay in the process, which sends and receives.
    Command::new(env!("CARGO_BIN_EXE_messages"))
        .env("SCAFRA_DEV_RELOAD", "false")
        .env("SCAFRA_PROFILE", "dev")
        .env("SCAFRA_SERVER_PORT", port.to_string())
        .env("SCAFRA_DATA_URL", database)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

/// The status and the body, or nothing when the service went away.
async fn ask(port: u16, method: &str, path: &str, body: &str) -> Option<(u16, String)> {
    let work = async {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.ok()?;
        let request = format!(
            "{method} {path} HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(request.as_bytes()).await.ok()?;
        let mut answer = String::new();
        stream.read_to_string(&mut answer).await.ok()?;
        let status = answer.split(' ').nth(1)?.parse().ok()?;
        let (_, body) = answer.split_once("\r\n\r\n")?;
        Some((status, body.to_owned()))
    };
    tokio::time::timeout(Duration::from_secs(10), work)
        .await
        .ok()
        .flatten()
}

async fn number(database: &sqlx::PgPool, sql: &'static str) -> i64 {
    sqlx::query(sql).fetch_one(database).await.unwrap().get(0)
}

/// Waits until the query answers `expected`. A crashed process holds the right
/// to send for a few seconds.
async fn becomes(database: &sqlx::PgPool, sql: &'static str, expected: i64) {
    let started = Instant::now();
    loop {
        let now = number(database, sql).await;
        if now == expected {
            return;
        }
        let waited = started.elapsed();
        assert!(waited < Duration::from_secs(60), "{sql}: {now}, not {expected}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// A database of its own for each test, in one server.
async fn database(name: &str) -> (sqlx::PgPool, String) {
    let container = Container::new("postgres", "postgres:17-alpine", 5432)
        .environment("POSTGRES_PASSWORD", "postgres")
        .ready_when(["pg_isready", "-h", "127.0.0.1", "-U", "postgres"]);
    let place = tokio::task::spawn_blocking(move || container.start("messages-restart"))
        .await
        .unwrap()
        .unwrap();
    let server = format!("postgres://postgres:postgres@127.0.0.1:{}", place.port());
    let main = sqlx::PgPool::connect(&format!("{server}/postgres"))
        .await
        .unwrap();
    let name = format!("restart_{}_{name}", std::process::id());
    let sql = format!("create database {name}");
    main.execute(sqlx::AssertSqlSafe(sql)).await.unwrap();
    main.close().await;
    let url = format!("{server}/{name}");
    (sqlx::PgPool::connect(&url).await.unwrap(), url)
}

const RESERVED: &str = "select count(*) from reservations";
const DIFFERENT: &str = "select count(distinct order_id) from reservations";
const OUTBOX: &str = "select count(*) from scafra_outbox";

#[tokio::test(flavor = "multi_thread")]
async fn a_message_that_a_crash_interrupted_is_handled_after_the_start() {
    let (database, url) = database("crash").await;
    let mut service = Service::start(&url).await;
    service.order("long", 1).await;
    service.reserve_called(1).await;
    // The other function, `count_orders`, is done with it by now.
    service.crash();
    assert_eq!(number(&database, RESERVED).await, 0);
    assert_eq!(number(&database, OUTBOX).await, 1);

    service.restart().await;
    becomes(&database, RESERVED, 1).await;
    becomes(&database, OUTBOX, 0).await;
    // Each function gets the message again: at least once.
    assert_eq!(service.seen("counted").await, 1);
    database.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn messages_that_nobody_began_with_are_handled_after_the_start() {
    let (database, url) = database("stop").await;
    let mut service = Service::start(&url).await;
    // One key, so they wait for each other. The first one runs long enough
    // for the stop to come before the second begins.
    for amount in 1..=3 {
        service.order("long", amount).await;
    }
    service.reserve_called(1).await;
    service.terminate();
    // The first one could finish.
    assert_eq!(number(&database, RESERVED).await, 1);
    assert_eq!(number(&database, OUTBOX).await, 2);

    service.restart().await;
    becomes(&database, RESERVED, 3).await;
    becomes(&database, OUTBOX, 0).await;
    assert_eq!(number(&database, DIFFERENT).await, 3);
    // The one that was handled everywhere does not come again.
    assert_eq!(service.seen("calls").await, 2);
    database.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn two_instances_do_not_send_what_the_other_holds() {
    let (database, url) = database("two").await;
    let first = Service::start(&url).await;
    let second = Service::start(&url).await;
    for amount in 0..20 {
        let service = if amount % 2 == 0 { &first } else { &second };
        // Slow enough that messages are held while the other one looks.
        service.order("slow", amount).await;
    }
    becomes(&database, RESERVED, 20).await;
    becomes(&database, OUTBOX, 0).await;
    assert_eq!(number(&database, DIFFERENT).await, 20);
    // Each message was handled in one of them, once.
    let counted = first.seen("counted").await + second.seen("counted").await;
    let calls = first.seen("calls").await + second.seen("calls").await;
    assert_eq!((counted, calls), (20, 20));
    database.close().await;
}
