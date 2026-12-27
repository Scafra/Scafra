//! What a release build does and does not have in it.

use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    time::Duration,
};

const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

fn build() -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let target = root.join("../../target/shop-release");
    let status = Command::new(env!("CARGO"))
        .args(["build", "--release", "--offline", "--manifest-path"])
        .arg(root.join("Cargo.toml"))
        .env("CARGO_TARGET_DIR", &target)
        .env("SCAFRA_BUILD_COMMIT", COMMIT)
        // What is in the program does not depend on these.
        .env("CARGO_PROFILE_RELEASE_OPT_LEVEL", "0")
        .status()
        .unwrap();
    assert!(status.success());
    target.join("release/shop")
}

struct Program {
    file: PathBuf,
    directory: PathBuf,
}

impl Program {
    fn command(&self, arguments: &[&str]) -> Command {
        let database = self.directory.join("shop.db");
        let mut command = Command::new(&self.file);
        command
            .current_dir(&self.directory)
            .env_clear()
            .env(
                "SCAFRA_DATA_URL",
                format!("sqlite://{}", database.display()),
            )
            .env(
                "SCAFRA_DATA__DATABASES__REPORTING__URL",
                format!("sqlite://{}", self.directory.join("sales.db").display()),
            )
            .args(arguments);
        command
    }

    fn run(&self, arguments: &[&str]) -> Output {
        self.command(arguments).output().unwrap()
    }
}

struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn get(port: u16, path: &str) -> Option<String> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).ok()?;
    let request = format!("GET {path} HTTP/1.1\r\nhost: shop\r\nconnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).ok()?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer).ok()?;
    Some(answer)
}

#[test]
fn a_release_waits_for_its_schema_and_has_no_tools_for_development() {
    let file = build();
    let bytes = std::fs::read(&file).unwrap();
    let contains = |text: &str| {
        bytes
            .windows(text.len())
            .any(|window| window == text.as_bytes())
    };
    assert!(contains("_sqlx_migrations"), "the search does not work");
    for text in [
        "scafra.dev-service",
        "SCAFRA_CONTAINER_RUNTIME",
        "postgres:17-alpine",
        "SCAFRA_DEV_BUILD_ERRORS",
        "The build failed",
    ] {
        assert!(!contains(text), "`{text}` is in the release");
    }

    let directory = std::env::temp_dir().join(format!("scafra-release-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let program = Program {
        file,
        directory: directory.clone(),
    };

    let refused = program.run(&[]);
    let log = String::from_utf8_lossy(&refused.stdout);
    assert!(!refused.status.success());
    assert!(log.contains("SCF0604"), "{log}");
    assert!(
        log.contains("run them with `<application> migrate`"),
        "{log}"
    );

    let migrated = program.run(&["migrate"]);
    assert!(migrated.status.success(), "{migrated:?}");

    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let _running = Running(
        program
            .command(&[
                "--actuator.endpoints=info",
                &format!("--server.port={port}"),
            ])
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let info = (0..100)
        .find_map(|_| {
            get(port, "/info").or_else(|| {
                std::thread::sleep(Duration::from_millis(100));
                None
            })
        })
        .expect("the server did not start");
    for expected in [
        r#""name":"shop""#,
        r#""version":"1.2.3""#,
        &format!(r#""commit":"{COMMIT}""#),
    ] {
        assert!(info.contains(expected), "{expected}: {info}");
    }
    std::fs::remove_dir_all(directory).unwrap();
}
