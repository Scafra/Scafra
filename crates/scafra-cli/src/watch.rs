//! `scafra test --watch`: runs the tests again that a change can affect.
//!
//! Cargo knows which test programs depend on a file, because it builds only
//! those again. The others would give the same result.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
};

use anyhow::{Context, Result};
use serde_json::Value;

use crate::filesystem::{project_snapshot, resolve_poll_interval, Snapshot};

/// A program with tests.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct TestProgram {
    name: String,
    file: PathBuf,
    /// Where Cargo would run it.
    package: PathBuf,
}

/// What Cargo says about a build.
#[derive(Default)]
struct Build {
    all: BTreeSet<TestProgram>,
    /// Built because something they use has changed.
    changed: BTreeSet<TestProgram>,
}

/// Runs the tests, and again after each change.
pub(crate) fn test(watch: bool, poll_interval: Option<&str>, arguments: &[String]) -> Result<()> {
    if !watch {
        let status = Command::new("cargo")
            .arg("test")
            .args(arguments)
            .status()
            .context("could not start cargo test")?;
        if !status.success() {
            std::process::exit(status.code().unwrap_or(1));
        }
        return Ok(());
    }
    let environment = std::env::var_os("SCAFRA_DEV_POLL_INTERVAL_MS");
    let interval = resolve_poll_interval(poll_interval, environment.as_deref())?;
    let root = std::env::current_dir().context("could not determine the project directory")?;
    let mut snapshot = project_snapshot(&root, None)?;
    let mut failed = BTreeSet::new();
    let mut started = false;
    let mut only_code = true;
    loop {
        match build()? {
            None => println!("\nThe build failed; waiting for the next change..."),
            Some(build) => {
                let programs = affected(&build, started && only_code, &failed);
                started = true;
                failed = run(&programs, build.all.len(), arguments)?;
                only_code = true;
            }
        }
        println!("Waiting for changes. Ctrl-C ends it.");
        loop {
            thread::sleep(interval);
            let current = project_snapshot(&root, None)?;
            if current != snapshot {
                only_code &= changes_only_code(&snapshot, &current);
                snapshot = current;
                break;
            }
        }
    }
}

/// Programs read other files, such as the configuration, when they run. Cargo
/// does not know those.
fn changes_only_code(before: &Snapshot, after: &Snapshot) -> bool {
    let is_changed = |one: &Snapshot, other: &Snapshot| {
        one.iter()
            .filter(|entry| !other.contains(entry))
            .map(|(path, ..)| path.clone())
            .collect::<Vec<_>>()
    };
    is_changed(before, after)
        .into_iter()
        .chain(is_changed(after, before))
        // A folder changes when a file is added.
        .filter(|path| path.extension().is_some())
        .all(|path| path.extension().is_some_and(|extension| extension == "rs"))
}

fn affected(
    build: &Build,
    only_changed: bool,
    failed: &BTreeSet<TestProgram>,
) -> BTreeSet<TestProgram> {
    if !only_changed {
        return build.all.clone();
    }
    let still_there = failed.intersection(&build.all).cloned();
    build.changed.iter().cloned().chain(still_there).collect()
}

/// Builds every test program. `None` when it is not possible.
fn build() -> Result<Option<Build>> {
    let output = Command::new("cargo")
        .args([
            "test",
            "--no-run",
            "--message-format=json-render-diagnostics",
        ])
        .stderr(Stdio::inherit())
        .output()
        .context("could not start cargo test")?;
    if !output.status.success() {
        return Ok(None);
    }
    Ok(Some(read(&String::from_utf8_lossy(&output.stdout))))
}

fn read(messages: &str) -> Build {
    let mut build = Build::default();
    for line in messages.lines() {
        let Ok(message) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let (Some(file), Some(manifest), true) = (
            message["executable"].as_str(),
            message["manifest_path"].as_str(),
            message["profile"]["test"] == true,
        ) else {
            continue;
        };
        let kind = message["target"]["kind"][0].as_str().unwrap_or_default();
        let name = message["target"]["name"].as_str().unwrap_or_default();
        let program = TestProgram {
            name: match kind {
                "test" => format!("tests/{name}"),
                _ => format!("{name} ({kind})"),
            },
            file: file.into(),
            package: Path::new(manifest)
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .to_owned(),
        };
        if message["fresh"] != true {
            build.changed.insert(program.clone());
        }
        build.all.insert(program);
    }
    build
}

/// Returns the programs with a test that failed.
fn run(
    programs: &BTreeSet<TestProgram>,
    count: usize,
    arguments: &[String],
) -> Result<BTreeSet<TestProgram>> {
    if programs.is_empty() {
        println!("\nNo test depends on what was changed.");
        return Ok(BTreeSet::new());
    }
    println!("\nRunning {} of {count} test programs", programs.len());
    let mut failed = BTreeSet::new();
    for program in programs {
        println!("\n{}", program.name);
        let status = Command::new(&program.file)
            .args(arguments.iter().filter(|argument| *argument != "--"))
            .current_dir(&program.package)
            .env("CARGO_MANIFEST_DIR", &program.package)
            .status()
            .with_context(|| format!("could not start {}", program.file.display()))?;
        if !status.success() {
            failed.insert(program.clone());
        }
    }
    match failed.len() {
        0 => println!("All of them passed."),
        _ => {
            let names = failed.iter().map(|program| program.name.as_str());
            println!("Failed: {}", names.collect::<Vec<_>>().join(", "));
        }
    }
    Ok(failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_programs_that_were_built_again_run() {
        let message = |name: &str, kind: &str, fresh: bool| {
            serde_json::json!({
                "reason": "compiler-artifact", "manifest_path": "/shop/Cargo.toml",
                "target": {"kind": [kind], "name": name}, "profile": {"test": true},
                "executable": format!("/shop/target/{name}"), "fresh": fresh,
            })
            .to_string()
        };
        let messages = [
            message("shop", "bin", true),
            message("orders", "test", false),
            message("mail", "test", true),
        ];
        let build = read(&messages.join("\n"));
        let names = |programs: BTreeSet<TestProgram>| {
            programs
                .into_iter()
                .map(|program| program.name)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names(affected(&build, true, &BTreeSet::new())),
            ["tests/orders"]
        );
        assert_eq!(names(affected(&build, false, &BTreeSet::new())).len(), 3);
        // A test that failed runs until it passes.
        let failed = build
            .all
            .iter()
            .filter(|program| program.name == "tests/mail")
            .cloned()
            .collect();
        assert_eq!(
            names(affected(&build, true, &failed)),
            ["tests/mail", "tests/orders"]
        );
    }

    #[test]
    fn a_change_of_the_configuration_affects_every_test() {
        let entry = |name: &str, size| (PathBuf::from(name), None, size);
        let before = vec![
            entry("src", 1),
            entry("src/main.rs", 1),
            entry("application.yaml", 1),
        ];
        let mut after = before.clone();
        after[1] = entry("src/main.rs", 2);
        assert!(changes_only_code(&before, &after));
        after[2] = entry("application.yaml", 2);
        assert!(!changes_only_code(&before, &after));
    }
}
