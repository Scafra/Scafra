use serde_json::Value;
use std::{path::PathBuf, process::Command};

#[test]
fn what_runs_while_compiling_brings_no_runtime() {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.toml");
    let output = Command::new(env!("CARGO"))
        .args([
            "metadata",
            "--no-deps",
            "--format-version",
            "1",
            "--manifest-path",
        ])
        .arg(&manifest)
        .output()
        .expect("cargo metadata should be available to dependency tests");

    assert!(
        output.status.success(),
        "cargo metadata failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let metadata: Value =
        serde_json::from_slice(&output.stdout).expect("cargo metadata should be valid JSON");
    let packages = metadata["packages"]
        .as_array()
        .expect("cargo metadata should contain packages");

    let package = |name: &str| {
        packages
            .iter()
            .find(|package| package["name"] == name)
            .unwrap_or_else(|| panic!("cargo metadata is missing package {name}"))
    };
    let dependency_names = |name: &str| {
        package(name)["dependencies"]
            .as_array()
            .expect("cargo metadata package should contain dependencies")
            .iter()
            .map(|dependency| dependency["name"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };

    let of_scafra = |name: &str| {
        let mut names = dependency_names(name);
        names.retain(|name| name.starts_with("scafra"));
        names.sort();
        names.dedup();
        names
    };
    assert!(of_scafra("scafra-plan").is_empty());
    assert_eq!(of_scafra("scafra-foundation"), ["scafra-plan"]);
    // These run on the computer that compiles. With more of Scafra they would
    // compile Tokio and the logging a second time in each application.
    assert_eq!(of_scafra("scafra-build"), ["scafra-plan"]);
    assert_eq!(of_scafra("scafra-macros"), ["scafra-build", "scafra-plan"]);

    for consumer in ["scafra-core", "scafra-cli"] {
        assert!(
            dependency_names(consumer)
                .iter()
                .any(|name| name == "scafra-foundation"),
            "{consumer} must declare a direct scafra-foundation dependency"
        );
    }
}
