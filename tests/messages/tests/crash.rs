//! Two services in processes of their own are killed again and again while they
//! talk. Every order that was saved is reserved, and none of them twice.
#![cfg(any(feature = "kafka", feature = "nats", feature = "amqp"))]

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

const ORDERS: usize = 300;

struct Service {
    role: &'static str,
    database: String,
    port: u16,
    prefix: String,
    process: Child,
}

impl Service {
    async fn start(role: &'static str, database: &str, prefix: &str) -> Self {
        let port = free_port();
        let process = spawn(role, database, port, prefix);
        let service = Self {
            role,
            database: database.to_owned(),
            port,
            prefix: prefix.to_owned(),
            process,
        };
        service.ready().await;
        service
    }

    async fn ready(&self) {
        let started = Instant::now();
        while self.ask("GET", "/seen", "").await != Some(200) {
            let limit = Duration::from_secs(20);
            assert!(started.elapsed() < limit, "{} does not start", self.role);
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// As when the power goes: nothing in the process can react.
    async fn crash_and_start(&mut self) {
        self.process.kill().unwrap();
        self.process.wait().unwrap();
        self.process = spawn(self.role, &self.database, self.port, &self.prefix);
        self.ready().await;
    }

    /// The status, or nothing when the service went away.
    async fn ask(&self, method: &str, path: &str, body: &str) -> Option<u16> {
        ask(self.port, method, path, body).await
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

fn spawn(role: &str, database: &str, port: u16, prefix: &str) -> Child {
    Command::new(env!("CARGO_BIN_EXE_messages"))
        .env("SCAFRA_DEV_RELOAD", "false")
        .env(
            "SCAFRA_PROFILE",
            if cfg!(feature = "kafka") {
                "kafka"
            } else {
                "dev"
            },
        )
        .env("SCAFRA_SERVER_PORT", port.to_string())
        .env("SCAFRA_DATA_URL", database)
        .env("SCAFRA_MESSAGING_PREFIX", prefix)
        // Each of them reads what the other writes.
        .env(
            "SCAFRA_MESSAGING_FORMAT",
            if role == "shop" {
                "cloudevents"
            } else {
                "cloudevents-structured"
            },
        )
        .env(
            "SCAFRA_MESSAGING_CONSUME",
            (role == "warehouse").to_string(),
        )
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

async fn ask(port: u16, method: &str, path: &str, body: &str) -> Option<u16> {
    let work = async {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.ok()?;
        let request = format!(
            "{method} {path} HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(request.as_bytes()).await.ok()?;
        let mut answer = String::new();
        stream.read_to_string(&mut answer).await.ok()?;
        answer.split(' ').nth(1)?.parse().ok()
    };
    tokio::time::timeout(Duration::from_secs(10), work)
        .await
        .ok()
        .flatten()
}

async fn number(database: &sqlx::PgPool, sql: &'static str) -> i64 {
    sqlx::query(sql).fetch_one(database).await.unwrap().get(0)
}

#[tokio::test(flavor = "multi_thread")]
async fn no_message_is_lost_when_both_services_crash() {
    let container = Container::new("postgres", "postgres:17-alpine", 5432)
        .environment("POSTGRES_PASSWORD", "postgres")
        .arguments(["-c", "max_connections=200"])
        .ready_when(["pg_isready", "-h", "127.0.0.1", "-U", "postgres"]);
    let place = tokio::task::spawn_blocking(move || container.start("messages-crash"))
        .await
        .unwrap()
        .unwrap();
    let server = format!("postgres://postgres:postgres@127.0.0.1:{}", place.port());
    let run = format!("crash_{}", std::process::id());
    let main = sqlx::PgPool::connect(&format!("{server}/postgres"))
        .await
        .unwrap();
    let mut urls = Vec::new();
    for name in ["shop", "warehouse"] {
        let sql = format!("create database {run}_{name}");
        main.execute(sqlx::AssertSqlSafe(sql)).await.unwrap();
        urls.push(format!("{server}/{run}_{name}"));
    }
    let prefix = format!("{run}.");
    let mut warehouse = Service::start("warehouse", &urls[1], &prefix).await;
    let mut shop = Service::start("shop", &urls[0], &prefix).await;

    let port = shop.port;
    let customers = tokio::spawn(async move {
        let mut accepted = 0;
        for order in 0..ORDERS {
            let body = format!("{{\"item\": \"item-{}\", \"amount\": {order}}}", order % 7);
            if ask(port, "POST", "/orders", &body).await == Some(200) {
                accepted += 1;
            } else {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
        accepted
    });
    let mut crashes = 0;
    while !customers.is_finished() {
        tokio::time::sleep(Duration::from_millis(150)).await;
        shop.crash_and_start().await;
        tokio::time::sleep(Duration::from_millis(150)).await;
        warehouse.crash_and_start().await;
        crashes += 2;
    }
    let accepted: i64 = customers.await.unwrap();

    let orders = sqlx::PgPool::connect(&urls[0]).await.unwrap();
    let reservations = sqlx::PgPool::connect(&urls[1]).await.unwrap();
    // A crash can hide the answer for an order that was saved.
    let saved = number(&orders, "select count(*) from orders").await;
    assert!(accepted > 50 && saved >= accepted, "{accepted} of {saved}");
    let started = Instant::now();
    let reserved = "select count(*) from reservations";
    while number(&reservations, reserved).await < saved {
        let now = number(&reservations, reserved).await;
        let waited = started.elapsed();
        assert!(waited < Duration::from_secs(60), "{now} of {saved} came");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // Time for one that comes twice.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let different = "select count(distinct order_id) from reservations";
    assert_eq!(number(&reservations, reserved).await, saved);
    assert_eq!(number(&reservations, different).await, saved);
    assert_eq!(
        number(&orders, "select count(*) from scafra_outbox").await,
        0
    );
    println!("{crashes} crashes, {accepted} answers, {saved} orders saved and reserved");

    drop((shop, warehouse));
    orders.close().await;
    reservations.close().await;
    for name in ["shop", "warehouse"] {
        let sql = format!("drop database {run}_{name}");
        main.execute(sqlx::AssertSqlSafe(sql)).await.unwrap();
    }
}
