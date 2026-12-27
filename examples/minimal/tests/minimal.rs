//! The smallest application has at most ten lines and answers requests.

use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    process::{Child, Command},
    thread,
    time::Duration,
};

struct Stop(Child);

impl Drop for Stop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn ten_lines_are_enough() {
    let source = include_str!("../src/main.rs");
    assert!(source.lines().count() <= 10);

    let port = TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .expect("a free port")
        .port();
    let _application = Stop(
        Command::new(env!("CARGO_BIN_EXE_minimal"))
            .env("SCAFRA_DEV_RELOAD", "false")
            .env("SCAFRA_SERVER_PORT", port.to_string())
            .spawn()
            .expect("the application starts"),
    );
    for _ in 0..200 {
        if let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)) {
            stream
                .write_all(b"GET /hello HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
                .expect("the request is sent");
            let mut answer = String::new();
            stream.read_to_string(&mut answer).expect("an answer");
            assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
            assert!(answer.ends_with("Hello from Scafra"), "{answer}");
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
    panic!("the application did not start");
}
