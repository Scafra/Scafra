//! Starts the application as a process and stops it as a container platform
//! would.
#![cfg(unix)]

use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    process::{Child, Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};

struct Application {
    process: Option<Child>,
    port: u16,
}

impl Application {
    fn command(port: u16) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_lifecycle"));
        command
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .env("SCAFRA_DEV_RELOAD", "false")
            .env("SCAFRA_SERVER_PORT", port.to_string())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    fn start(environment: &[(&str, &str)]) -> Self {
        let port = TcpListener::bind("127.0.0.1:0")
            .and_then(|listener| listener.local_addr())
            .expect("a free port")
            .port();
        let process = Self::command(port)
            .env("SCAFRA_LIMITS_ATTEMPTS", "3")
            .env("SCAFRA_LIMITS_PAUSE_MS", "700")
            .envs(environment.iter().copied())
            .spawn()
            .expect("the application starts");
        let application = Self {
            process: Some(process),
            port,
        };
        let end = Instant::now() + Duration::from_secs(10);
        while get(port, "/ready").is_none_or(|(status, _)| status != 200) {
            assert!(Instant::now() < end, "the application did not become ready");
            thread::sleep(Duration::from_millis(20));
        }
        application
    }

    fn terminate(&self) {
        let id = self.process.as_ref().expect("a running process").id();
        let sent = Command::new("kill")
            .args(["-TERM", &id.to_string()])
            .status()
            .expect("kill runs");
        assert!(sent.success());
    }

    fn output(mut self) -> Output {
        let process = self.process.take().expect("a running process");
        process.wait_with_output().expect("the process ends")
    }
}

impl Drop for Application {
    fn drop(&mut self) {
        if let Some(mut process) = self.process.take() {
            let _ = process.kill();
            let _ = process.wait();
        }
    }
}

/// One request on its own connection. `None` when no whole answer came back.
fn get(port: u16, path: &str) -> Option<(u16, String)> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
    )
    .ok()?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer).ok()?;
    let status = answer.split(' ').nth(1)?.parse().ok()?;
    let body = answer.split_once("\r\n\r\n")?.1.to_owned();
    Some((status, body))
}

/// What a load balancer does: it asks for readiness, and sends requests to an
/// instance until it answers that it is not ready.
#[test]
fn a_rolling_update_under_load_loses_no_requests() {
    let old = Application::start(&[
        ("SCAFRA_SHUTDOWN_READINESS_DELAY_SECONDS", "2"),
        ("SCAFRA_SHUTDOWN_GRACE_PERIOD_SECONDS", "10"),
    ]);
    let new = Application::start(&[]);
    assert_eq!(
        get(new.port, "/health/started").map(|answer| answer.0),
        Some(200)
    );
    let (old_port, new_port) = (old.port, new.port);

    let clients: Vec<_> = (0..8)
        .map(|client| {
            thread::spawn(move || {
                // Slow requests are still running when the old one stops.
                let path = if client % 2 == 0 { "/" } else { "/slow" };
                let (mut to_old, mut to_new, mut switched) = (0, 0, false);
                let end = Instant::now() + Duration::from_secs(5);
                while Instant::now() < end {
                    switched =
                        switched || get(old_port, "/ready").is_none_or(|(status, _)| status != 200);
                    let port = if switched { new_port } else { old_port };
                    let answer = get(port, path);
                    assert_eq!(
                        answer.as_ref().map(|(status, _)| *status),
                        Some(200),
                        "lost a request for {path}, switched: {switched}"
                    );
                    *(if switched { &mut to_new } else { &mut to_old }) += 1;
                }
                (to_old, to_new)
            })
        })
        .collect();

    thread::sleep(Duration::from_secs(1));
    old.terminate();
    thread::sleep(Duration::from_millis(500));
    assert_eq!(get(old_port, "/ready").map(|answer| answer.0), Some(503));
    assert_eq!(get(old_port, "/live").map(|answer| answer.0), Some(200));
    assert_eq!(get(old_port, "/").map(|answer| answer.0), Some(200));

    for client in clients {
        let (to_old, to_new) = client.join().expect("no request is lost");
        assert!(to_old > 0 && to_new > 0, "old: {to_old}, new: {to_new}");
    }
    let output = old.output();
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("stopped"));
}

#[test]
fn a_hanging_hook_does_not_keep_the_process_past_the_deadline() {
    for kind in ["async", "sync"] {
        let application = Application::start(&[
            ("SCAFRA_SHUTDOWN_GRACE_PERIOD_SECONDS", "2"),
            ("HANG", kind),
        ]);
        let started = Instant::now();
        application.terminate();
        let output = application.output();
        let elapsed = started.elapsed();
        assert!(!output.status.success(), "{kind}: a failure is reported");
        assert!(
            elapsed < Duration::from_millis(2400),
            "{kind}: stopped after {elapsed:?}"
        );
        assert!(elapsed > Duration::from_secs(1), "{kind}: {elapsed:?}");
    }
}

#[test]
fn every_configuration_problem_is_listed_with_key_source_and_type() {
    let output = Application::command(1)
        .env("SCAFRA_SERVER_PORT", "secret-port")
        .env("SCAFRA_LIMITS_ATTEMPTS", "secret-many")
        .env("SCAFRA_LIMITS_PAUSE_MS", "secret-pause")
        .output()
        .expect("the application runs");
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(errors.contains("3 problem(s)"), "{errors}");
    let line = |key: &str| {
        errors
            .lines()
            .find(|line| line.contains(key))
            .unwrap_or_else(|| panic!("no line for {key}: {errors}"))
    };
    assert!(line("server.port").contains("environment") && line("server.port").contains("u16"));
    assert!(line("limits.attempts").contains("environment"));
    assert!(line("limits.attempts").contains("u16"));
    assert!(line("limits.pause_ms").contains("u64"));
    assert!(!errors.contains("secret-"), "{errors}");
}

#[test]
fn a_missing_issuer_is_named() {
    let output = Application::command(1)
        .env("SCAFRA_LIMITS_ATTEMPTS", "3")
        .env("SCAFRA_LIMITS_PAUSE_MS", "1")
        .env("SCAFRA_SECURITY_ENABLED", "true")
        .env("SCAFRA_SECURITY_JWT_ENABLED", "true")
        .output()
        .expect("the application runs");
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(errors.contains("security.jwt.issuer_uri"), "{errors}");
}

#[test]
fn both_log_formats_carry_the_trace_id() {
    for (format, json) in [("json", true), ("text", false)] {
        let application = Application::start(&[
            ("SCAFRA_LOGGING_FORMAT", format),
            ("SCAFRA_LOGGING_LEVEL", "debug"),
        ]);
        assert_eq!(get(application.port, "/").map(|answer| answer.0), Some(200));
        application.terminate();
        let output = application.output();
        let logs = String::from_utf8_lossy(&output.stdout).into_owned()
            + &String::from_utf8_lossy(&output.stderr);
        let line = logs
            .lines()
            .find(|line| line.contains("request completed"))
            .unwrap_or_else(|| panic!("no request in the {format} log: {logs}"));
        assert!(line.contains("trace_id"), "{line}");
        assert_eq!(line.starts_with('{') && line.ends_with('}'), json, "{line}");
    }
}
