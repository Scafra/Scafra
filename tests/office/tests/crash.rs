//! Kills the process again and again while it reads a million rows.

use std::{
    io::{Read as _, Write as _},
    net::TcpStream,
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

const ROWS: u64 = 1_000_000;

fn start(place: &Path, port: u16) -> Child {
    let mut log = std::fs::File::options();
    let log = log.append(true).create(true).open(place.join("log"));
    let log = log.expect("a log");
    let child = Command::new(env!("CARGO_BIN_EXE_office"))
        .env(
            "SCAFRA_DATA_URL",
            format!("sqlite://{}/office.db?mode=rwc", place.display()),
        )
        .env("SCAFRA_SERVER_PORT", port.to_string())
        // Otherwise the process that we kill is the one that watches the files.
        .env("SCAFRA_DEV_RELOAD", "false")
        .stdout(Stdio::from(log.try_clone().expect("a log")))
        .stderr(log)
        .spawn()
        .expect("the application");
    let begun = Instant::now();
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(
            begun.elapsed() < Duration::from_secs(30),
            "it does not start"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    child
}

fn send(port: u16, what: &str, body: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("a connection");
    let limit = Some(Duration::from_secs(60));
    stream.set_read_timeout(limit).expect("a limit");
    let request = format!(
        "{what} HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n\
         content-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).expect("sent");
    let mut answer = String::new();
    stream.read_to_string(&mut answer).expect("an answer");
    answer
}

#[test]
fn a_million_rows_survive_a_crash() {
    let place = std::env::temp_dir().join(format!("scafra-crash-{}", std::process::id()));
    std::fs::create_dir_all(&place).expect("a folder");
    let file = place.join("prices.csv");
    let mut rows = std::io::BufWriter::new(std::fs::File::create(&file).expect("a file"));
    writeln!(rows, "item,cents").expect("written");
    for number in 1..=ROWS {
        writeln!(rows, "\"item, {number}\",{number}").expect("written");
    }
    rows.into_inner()
        .expect("written")
        .sync_all()
        .expect("written");

    // Not one that the system gives to connections: whoever asks again and again
    // whether somebody listens there ends up connected to itself.
    let is_free = |port: &u16| std::net::TcpListener::bind(("127.0.0.1", *port)).is_ok();
    let port = (21_000..22_000).find(is_free).expect("a port");
    let mut child = start(&place, port);
    let body = format!("{{\"file\":\"{}\",\"skip\":0}}", file.display());
    let answer = send(port, "POST /imports", &body);
    assert!(answer.starts_with("HTTP/1.1 202"), "{answer}");
    let log = || std::fs::read_to_string(place.join("log")).unwrap_or_default();
    for runs in 1..=2 {
        // The lock of a process that is gone lasts for half a minute.
        let begun = Instant::now();
        while log().matches("a batch runs").count() < runs {
            assert!(begun.elapsed() < Duration::from_secs(90), "{}", log());
            std::thread::sleep(Duration::from_millis(50));
        }
        std::thread::sleep(Duration::from_millis(1200));
        // As when the power goes.
        child.kill().expect("killed");
        child.wait().expect("ended");
        assert!(!log().contains("runs="), "it was too fast to be killed");
        child = start(&place, port);
    }
    let begun = Instant::now();
    while !log().contains("runs=") {
        if begun.elapsed() > Duration::from_secs(400) {
            child.kill().expect("killed");
            panic!("it is not done: {}", log());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let done = format!("runs=3 items={ROWS} skipped=0");
    assert!(log().contains(&done), "{}", log());
    let sum = send(port, "GET /prices/sum", "");
    let expected = format!("{ROWS} rows, {ROWS} items, {}", ROWS * (ROWS + 1) / 2);
    assert!(sum.ends_with(&expected), "{sum}");
    child.kill().expect("killed");
    child.wait().expect("ended");
    std::fs::remove_dir_all(&place).expect("removed");
}
