//! `cargo run` of a debug build starts the application again when a file changes.

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command},
    thread,
    time::{Duration, SystemTime},
};

/// Runs the embedded debug supervisor used by ordinary `cargo run`.
pub(crate) fn run_dev_supervisor(manifest_dir: &str, executable: PathBuf) -> i32 {
    let environment = std::env::var_os("SCAFRA_DEV_POLL_INTERVAL_MS");
    let poll_interval = match dev_poll_interval(environment.as_deref()) {
        Ok(interval) => interval,
        Err(message) => {
            eprintln!("{message}");
            return 1;
        }
    };
    let root = Path::new(manifest_dir);
    let mut snapshot = match dev_snapshot(root) {
        Ok(snapshot) => snapshot,
        Err(error) => {
            eprintln!("Scafra dev reload could not watch the project: {error}");
            return 1;
        }
    };
    let errors = scafra_dev::BuildErrors::of(root);
    errors.clear();
    let mut port = scafra_dev::DevPort::of(root);
    let mut child = match spawn_dev_child(&executable, &errors, &mut port) {
        Ok(child) => child,
        Err(error) => {
            eprintln!("Scafra dev reload could not start the application: {error}");
            return 1;
        }
    };
    println!(
        "Scafra dev reload: watching src, migrations, Cargo.toml, Cargo.lock and the configuration"
    );

    loop {
        thread::sleep(poll_interval);
        let current = match dev_snapshot(root) {
            Ok(snapshot) => snapshot,
            Err(error) => {
                eprintln!("Scafra dev reload could not inspect the project: {error}");
                continue;
            }
        };
        if current == snapshot {
            if child.try_wait().ok().flatten().is_some() {
                return 1;
            }
            port.follow();
            continue;
        }
        snapshot = current;
        println!("\nScafra dev reload: watched file changed, rebuilding...\n");
        // The running version keeps answering while the new one is built, and
        // stays when the build fails.
        if !matches!(errors.build(), Ok(true)) {
            eprintln!("Scafra dev reload: build failed; the previous version is still running");
            continue;
        }
        port.end(child);
        child = match spawn_dev_child(&executable, &errors, &mut port) {
            Ok(child) => child,
            Err(error) => {
                eprintln!("Scafra dev reload could not restart the application: {error}");
                return 1;
            }
        };
    }
}

fn dev_poll_interval(value: Option<&std::ffi::OsStr>) -> Result<Duration, &'static str> {
    let Some(value) = value else {
        return Ok(Duration::from_millis(500));
    };
    let milliseconds = value
        .to_str()
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|value| (100..=60000).contains(value))
        .ok_or(
            "SCAFRA_DEV_POLL_INTERVAL_MS must be an integer between 100 and 60000 milliseconds",
        )?;
    Ok(Duration::from_millis(milliseconds))
}

fn spawn_dev_child(
    executable: &Path,
    errors: &scafra_dev::BuildErrors,
    port: &mut scafra_dev::DevPort,
) -> std::io::Result<Child> {
    let mut command = Command::new(executable);
    command
        .args(std::env::args_os().skip(1))
        .env("SCAFRA_DEV_CHILD", "1")
        .env(scafra_dev::BUILD_ERRORS, errors.file());
    port.give(&mut command);
    command.spawn()
}

fn dev_snapshot(root: &Path) -> std::io::Result<Vec<(PathBuf, Option<SystemTime>, u64)>> {
    let mut files = Vec::new();
    collect_dev_files(&root.join("src"), &mut files)?;
    collect_dev_files(&root.join("migrations"), &mut files)?;
    for name in ["Cargo.toml", "Cargo.lock"] {
        let path = root.join(name);
        if path.exists() {
            let metadata = fs::metadata(&path)?;
            files.push((path, metadata.modified().ok(), metadata.len()));
        }
    }
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let path = entry.path();
        let is_configuration = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("application"));
        if is_configuration && is_dev_file(&path) && entry.file_type()?.is_file() {
            let metadata = fs::metadata(&path)?;
            files.push((path, metadata.modified().ok(), metadata.len()));
        }
    }
    files.sort_by(|left, right| left.0.cmp(&right.0));
    Ok(files)
}

fn collect_dev_files(
    path: &Path,
    files: &mut Vec<(PathBuf, Option<SystemTime>, u64)>,
) -> std::io::Result<()> {
    if !path.exists() {
        return Ok(());
    }
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let path = entry.path();
        if path
            .file_name()
            .is_some_and(|name| name == "target" || name == ".git")
        {
            continue;
        }
        if entry.file_type()?.is_dir() {
            collect_dev_files(&path, files)?;
        } else if entry.file_type()?.is_file() && is_dev_file(&path) {
            let metadata = fs::metadata(&path)?;
            files.push((path, metadata.modified().ok(), metadata.len()));
        }
    }
    Ok(())
}

fn is_dev_file(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|extension| extension.to_str()),
        Some("rs" | "sql" | "yml" | "yaml" | "toml" | "properties")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn development_polling_uses_validated_environment_or_default() {
        assert_eq!(dev_poll_interval(None), Ok(Duration::from_millis(500)));
        for milliseconds in [100, 750, 60000] {
            assert_eq!(
                dev_poll_interval(Some(OsStr::new(&milliseconds.to_string()))),
                Ok(Duration::from_millis(milliseconds))
            );
        }
        for invalid in [
            "0",
            "99",
            "60001",
            "-1",
            "18446744073709551616",
            "secret-value",
        ] {
            let error = dev_poll_interval(Some(OsStr::new(invalid))).unwrap_err();
            assert_eq!(
                error,
                "SCAFRA_DEV_POLL_INTERVAL_MS must be an integer between 100 and 60000 milliseconds"
            );
            assert!(!error.contains("secret-value"));
        }
    }
}
