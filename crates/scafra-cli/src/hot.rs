//! `scafra dev --hot`: new code goes into the running application.
//!
//! The work is done by `dx`, the tool of Dioxus with the linker of Subsecond.

use std::{
    net::TcpListener,
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{bail, Context, Result};

use crate::project::Project;

/// Starts the application under `dx`, and waits until it ends.
pub(crate) fn run(config_dir: Option<PathBuf>, config_file: Option<PathBuf>) -> Result<()> {
    if !Project::current()?.has_feature("hotpatch") {
        bail!("add the feature `hotpatch` to `scafra` in Cargo.toml: cargo add scafra --features hotpatch");
    }
    let found = Command::new("dx").arg("--version").output();
    let version = found
        .ok()
        .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
        .context("`dx` is needed: cargo install dioxus-cli --version 0.7.9 --locked")?;
    if !is_supported(&version) {
        bail!(
            "`dx` 0.7 is needed, and this is `{}`: cargo install dioxus-cli --version 0.7.9 --locked",
            version.trim()
        );
    }
    // `dx` has a server of its own, on the port that applications often use.
    let port = TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .context("no port is free")?
        .port();
    println!("Scafra dev: changes inside functions are used at once; restart for new routes, fields and components");
    let mut command = Command::new("dx");
    command
        .args(["serve", "--hotpatch", "--open", "false", "--platform"])
        .arg(platform())
        .args(["--port", &port.to_string()])
        .env("SCAFRA_DEV_RELOAD", "false");
    let absolute = |path: &Path| {
        std::path::absolute(path).with_context(|| format!("{} is not a path", path.display()))
    };
    if let Some(folder) = config_dir {
        command.env("SCAFRA_CONFIG_DIR", absolute(&folder)?);
    }
    if let Some(file) = config_file {
        command.env("SCAFRA_CONFIG_FILE", absolute(&file)?);
    }
    let status = command.status().context("could not start `dx`")?;
    if !status.success() {
        std::process::exit(status.code().unwrap_or(1));
    }
    Ok(())
}

const fn platform() -> &'static str {
    if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(windows) {
        "windows"
    } else {
        "linux"
    }
}

fn is_supported(version: &str) -> bool {
    version
        .split_whitespace()
        .nth(1)
        .is_some_and(|version| version.starts_with("0.7."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_version_that_scafra_knows_is_used() {
        assert!(is_supported("dioxus 0.7.9 (3e43ffa)"));
        assert!(!is_supported("dioxus 0.8.0-alpha.4"));
        assert!(!is_supported(""));
    }
}
