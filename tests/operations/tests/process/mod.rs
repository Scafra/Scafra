//! Starts the application as a process, and stops it.
#![allow(dead_code)]

use std::{net::TcpListener, process::Stdio, time::Duration};

use tokio::process::{Child, Command};

pub struct Application {
    process: Child,
    port: u16,
    folder: std::path::PathBuf,
}

pub fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .expect("a free port")
        .port()
}

impl Application {
    pub async fn start(environment: &[(&str, &str)]) -> Self {
        Self::start_at(environment, None).await
    }

    /// Waits for the readiness on another port.
    pub async fn start_at(environment: &[(&str, &str)], operations: Option<&str>) -> Self {
        let port = free_port();
        let folder = std::env::temp_dir().join(format!("scafra-operations-{port}"));
        std::fs::create_dir_all(&folder).expect("a folder for the database");
        let database = format!("sqlite://{}/notes.db?mode=rwc", folder.display());
        let is_secure = environment
            .iter()
            .any(|(name, _)| *name == "SCAFRA_SERVER_TLS_CERTIFICATE");
        let scheme = if is_secure { "https" } else { "http" };
        let process = Command::new(env!("CARGO_BIN_EXE_operations"))
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .env("SCAFRA_DEV_RELOAD", "false")
            .env("SCAFRA_SERVER_PORT", port.to_string())
            .env("SCAFRA_DATA_URL", database)
            .env(
                "SCAFRA_CLIENTS__NOTEBOOK__URL",
                format!("{scheme}://127.0.0.1:{port}"),
            )
            .envs(environment.iter().copied())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("the application starts");
        let mut application = Self {
            process,
            port,
            folder,
        };
        let probe = match operations {
            Some(port) => format!("http://127.0.0.1:{port}/ready"),
            None => application.url("/ready"),
        };
        let client = reqwest::Client::new();
        for _ in 0..500 {
            let ready = client
                .get(&probe)
                .bearer_auth("a-token-for-the-tests")
                .send()
                .await;
            if ready.is_ok_and(|answer| answer.status() == 200) {
                return application;
            }
            if application.process.try_wait().expect("a state").is_some() {
                panic!("the application stopped: {}", application.stop().await);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the application did not become ready");
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    /// What the application wrote.
    pub async fn stop(self) -> String {
        if let Some(id) = self.process.id() {
            let _ = std::process::Command::new("kill")
                .args(["-TERM", &id.to_string()])
                .status();
        }
        let output = tokio::time::timeout(Duration::from_secs(15), self.process.wait_with_output())
            .await
            .expect("the application stops")
            .expect("its output");
        let _ = std::fs::remove_dir_all(&self.folder);
        String::from_utf8_lossy(&output.stdout).into_owned()
            + &String::from_utf8_lossy(&output.stderr)
    }
}
