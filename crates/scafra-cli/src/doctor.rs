//! `scafra doctor`: what is missing, and the command that fixes it.

use std::{path::Path, process::Command};

use anyhow::Result;
use serde_json::json;

use crate::project::Project;

struct Check {
    name: &'static str,
    /// What was found, or what is wrong.
    result: Result<String, String>,
    /// The command that fixes it.
    fix: String,
    /// Without it, only a part of Scafra does not work.
    optional: bool,
}

fn version(program: &str, arguments: &[&str]) -> Result<String, String> {
    match Command::new(program).args(arguments).output() {
        Ok(output) if output.status.success() => Ok(String::from_utf8_lossy(&output.stdout)
            .lines()
            .next()
            .unwrap_or_default()
            .to_owned()),
        Ok(output) => Err(String::from_utf8_lossy(&output.stderr)
            .lines()
            .last()
            .unwrap_or("does not work")
            .to_owned()),
        Err(_) => Err("is not installed".to_owned()),
    }
}

/// `rustc 1.94.0 (...)` as `(1, 94)`.
fn release(text: &str) -> Option<(u32, u32)> {
    let mut numbers = text.split(' ').nth(1)?.split('.');
    Some((numbers.next()?.parse().ok()?, numbers.next()?.parse().ok()?))
}

fn needed() -> (u32, u32) {
    let mut numbers = env!("CARGO_PKG_RUST_VERSION")
        .split('.')
        .filter_map(|number| number.parse().ok());
    (
        numbers.next().unwrap_or_default(),
        numbers.next().unwrap_or_default(),
    )
}

fn tools() -> Vec<Check> {
    let (major, minor) = needed();
    let rust = version("rustc", &["--version"]).and_then(|found| {
        if release(&found).is_some_and(|release| release >= (major, minor)) {
            Ok(found)
        } else {
            Err(format!("{found} is too old; Scafra needs {major}.{minor}"))
        }
    });
    let containers = version(
        "docker",
        &["version", "--format", "Docker {{.Server.Version}}"],
    )
    .or_else(|_| version("podman", &["--version"]))
    .map_err(|_| "neither Docker nor Podman runs, so no database is started for you".to_owned());
    vec![
        Check {
            name: "Rust",
            result: rust,
            fix: "rustup update stable".to_owned(),
            optional: false,
        },
        Check {
            name: "Cargo",
            result: version("cargo", &["--version"]),
            fix: "rustup update stable".to_owned(),
            optional: false,
        },
        Check {
            name: "rustfmt",
            result: version("rustfmt", &["--version"]),
            fix: "rustup component add rustfmt".to_owned(),
            optional: true,
        },
        Check {
            name: "Clippy",
            result: version("cargo", &["clippy", "--version"]),
            fix: "rustup component add clippy".to_owned(),
            optional: true,
        },
        Check {
            name: "Containers",
            result: containers,
            fix: if cfg!(target_os = "linux") {
                "sudo systemctl start docker, or install it from https://docs.docker.com/engine/install"
            } else {
                "install Docker Desktop from https://docs.docker.com/get-started/get-docker"
            }
            .to_owned(),
            optional: true,
        },
    ]
}

fn project(root: &Path) -> Vec<Check> {
    if !root.join("Cargo.toml").is_file() {
        return Vec::new();
    }
    let project = match Project::at(root) {
        Ok(project) => project,
        Err(error) => {
            return vec![Check {
                name: "Project",
                result: Err(error.to_string()),
                fix: "scafra new my-app --kind crud".to_owned(),
                optional: false,
            }]
        }
    };
    let mut checks = vec![Check {
        name: "Project",
        result: Ok(format!(
            "uses scafra with {}",
            project.features().join(", ")
        )),
        fix: String::new(),
        optional: false,
    }];
    checks.push(Check {
        name: "Configuration",
        result: if project.configuration().is_file() {
            Ok(project.configuration().display().to_string())
        } else {
            Err("there is no application.yaml, so every setting has its default".to_owned())
        },
        fix: "scafra add actuator".to_owned(),
        optional: true,
    });
    let has_database = ["postgres", "mysql", "sqlite", "starter-api"]
        .iter()
        .any(|feature| project.has_feature(feature));
    if has_database {
        let build = std::fs::read_to_string(root.join("build.rs")).unwrap_or_default();
        checks.push(Check {
            name: "Migrations",
            result: if !root.join("migrations").is_dir() {
                Err("there is no `migrations` directory".to_owned())
            } else if !build.contains("track_sources") {
                Err("a new migration does not start a new build".to_owned())
            } else {
                Ok("migrations".to_owned())
            },
            fix: "scafra generate migration create_first_table".to_owned(),
            optional: true,
        });
    }
    checks
}

pub(crate) fn doctor(as_json: bool) -> Result<()> {
    let mut checks = tools();
    checks.extend(project(Path::new(".")));
    let failed = checks
        .iter()
        .any(|check| check.result.is_err() && !check.optional);
    if as_json {
        let checks = checks
            .iter()
            .map(|check| {
                json!({
                    "name": check.name,
                    "ok": check.result.is_ok(),
                    "optional": check.optional,
                    "text": check.result.as_ref().unwrap_or_else(|reason| reason),
                    "fix": check.result.is_err().then_some(&check.fix),
                })
            })
            .collect::<Vec<_>>();
        println!("{}", serde_json::Value::from(checks));
    } else {
        for check in &checks {
            match &check.result {
                Ok(found) => println!("ok       {:14} {found}", check.name),
                Err(reason) => println!(
                    "{} {:14} {reason}\n                        {}",
                    if check.optional {
                        "optional"
                    } else {
                        "missing "
                    },
                    check.name,
                    check.fix
                ),
            }
        }
    }
    if failed {
        std::process::exit(1);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_compared_by_number() {
        assert_eq!(release("rustc 1.100.0-nightly (x)"), Some((1, 100)));
        assert!(release("rustc 1.94.1 (x)").unwrap() >= needed());
        assert!(release("rustc 1.9.0").unwrap() < needed());
    }

    #[test]
    fn everything_that_can_fail_has_a_fix() {
        for check in tools() {
            assert!(!check.fix.is_empty(), "{}", check.name);
        }
    }
}
