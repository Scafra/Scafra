use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

struct TemporaryTarget(PathBuf);

impl TemporaryTarget {
    fn new() -> Self {
        let path = env::temp_dir().join(format!(
            "scafra-build-graph-compile-fail-{}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("temporary cargo target should be creatable");
        Self(path)
    }
}

impl Drop for TemporaryTarget {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn invalid_generated_graphs_fail_with_source_aware_diagnostics() {
    let fixtures = [
        (
            "missing",
            "Scafra graph is missing dependency `Missing` required by `Service`",
            "src/node.rs:7",
        ),
        (
            "duplicate",
            "Scafra graph has duplicate output `Shared`",
            "src/first.rs:4",
        ),
        (
            "cycle",
            "Scafra graph contains a dependency cycle: A -> B -> A",
            "src/a.rs:5",
        ),
        (
            "qualified",
            "Scafra graph is missing dependency `Dependency` required by `Service`",
            "src/service.rs:4",
        ),
        (
            "ambiguous",
            "Scafra graph is missing dependency `Shared` required by `Service`",
            "src/service.rs:5",
        ),
    ];
    let target = TemporaryTarget::new();
    let fixture_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");

    for (fixture, expected, source) in fixtures {
        let manifest = fixture_root.join(fixture).join("Cargo.toml");
        let output = Command::new("cargo")
            .args(["check", "--offline", "--color", "never", "--manifest-path"])
            .arg(&manifest)
            .env("CARGO_TARGET_DIR", &target.0)
            .output()
            .unwrap_or_else(|error| panic!("could not check {fixture} graph fixture: {error}"));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            !output.status.success(),
            "{fixture} fixture unexpectedly compiled"
        );
        assert!(stderr.contains(expected), "{fixture} stderr:\n{stderr}");
        assert!(
            stderr.contains(source),
            "{fixture} lost declaration line:\n{stderr}"
        );
        assert!(
            stderr.contains("src/"),
            "{fixture} lost source context:\n{stderr}"
        );
        if fixture == "ambiguous" {
            // `first::Shared` is a service, but the field names `second::Shared`.
            assert!(
                stderr.contains("crate::second::Shared"),
                "{fixture} did not identify which `Shared` is missing:\n{stderr}"
            );
            assert!(
                !stderr.contains("mismatched types"),
                "{fixture} reached a generated constructor mismatch:\n{stderr}"
            );
        }
    }

    // `#[scafra::main]` reads `src/main/` itself; a syntax error there must
    // name its line, not only the attribute. An attribute whose feature is
    // off names the feature and the command that selects it; a route that
    // needs a logged-in user stops at its attribute when `security` is off,
    // in words that `scafra` 2.0.0 can give too.
    for (fixture, locations) in [
        ("syntax_error", &["src/main/broken.rs:5:5: expected `;`"][..]),
        ("unclosed_brace", &["src/main/broken.rs:3:24: a bracket here"]),
        (
            "scheduled_without_jobs",
            &["`#[scheduled]` requires the `jobs` Cargo feature; `scafra add jobs` selects it\n --> src/main.rs:3:1"],
        ),
        (
            "roles_without_security",
            &[
                "--> src/main.rs:4:3",
                "--> src/main.rs:15:7",
                "no `security` in the root",
                "the item is gated behind the `security` feature",
            ],
        ),
    ] {
        let manifest = fixture_root.join(fixture).join("Cargo.toml");
        let output = Command::new("cargo")
            .args(["check", "--offline", "--color", "never", "--manifest-path"])
            .arg(&manifest)
            .env("CARGO_TARGET_DIR", &target.0)
            .output()
            .unwrap_or_else(|error| panic!("could not check {fixture} fixture: {error}"));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            !output.status.success(),
            "{fixture} fixture unexpectedly compiled"
        );
        // Windows names files with `\`; the locations above are written with `/`.
        let portable = stderr.replace('\\', "/");
        for location in locations {
            assert!(portable.contains(location), "{fixture} stderr:\n{stderr}");
        }
        if fixture == "roles_without_security" {
            // A controller whose routes are all public starts without it.
            assert!(
                !portable.contains("--> src/main.rs:23:"),
                "{fixture} stopped at a controller that starts:\n{stderr}"
            );
        }
    }

    let manifest = fixture_root.join("async_owned_dependency/Cargo.toml");
    let output = Command::new("cargo")
        .args(["check", "--offline", "--color", "never", "--manifest-path"])
        .arg(&manifest)
        .env("CARGO_TARGET_DIR", &target.0)
        .output()
        .expect("could not check async ownership fixture");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "async owned dependency fixture unexpectedly compiled"
    );
    assert!(
        stderr.contains("must be injected as `Arc<Database>`"),
        "async ownership diagnostic was not useful:\n{stderr}"
    );
    assert!(
        stderr.contains("src/main/providers.rs"),
        "async ownership diagnostic lost source context:\n{stderr}"
    );
    assert!(
        !stderr.contains("mismatched types"),
        "async ownership fixture reached a generated type mismatch:\n{stderr}"
    );

    let manifest = fixture_root.join("async_missing_shutdown/Cargo.toml");
    let output = Command::new("cargo")
        .args(["check", "--offline", "--color", "never", "--manifest-path"])
        .arg(&manifest)
        .env("CARGO_TARGET_DIR", &target.0)
        .output()
        .expect("could not check async shutdown fixture");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "async provider without a shutdown contract unexpectedly compiled"
    );
    assert!(
        stderr.contains("AsyncResource") && stderr.contains("UnmanagedPool"),
        "async shutdown trait-bound diagnostic was not useful:\n{stderr}"
    );
}

/// Two types with one name in different modules are two types, and a function
/// may provide a type that another crate owns.
#[test]
fn types_are_told_apart_by_their_full_path() {
    let target = env::temp_dir().join(format!("scafra-build-graph-paths-{}", std::process::id()));
    fs::create_dir_all(&target).expect("temporary cargo target should be creatable");
    let target = TemporaryTarget(target);
    for fixture in ["same_name", "foreign_output"] {
        let output = Command::new("cargo")
            .args(["check", "--offline", "--color", "never", "--manifest-path"])
            .arg(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("tests/fixtures")
                    .join(fixture)
                    .join("Cargo.toml"),
            )
            .env("CARGO_TARGET_DIR", &target.0)
            .output()
            .unwrap_or_else(|error| panic!("could not check {fixture} graph fixture: {error}"));
        assert!(
            output.status.success(),
            "{fixture} stderr:\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn a_test_replacement_of_the_wrong_type_does_not_compile() {
    let target = env::temp_dir().join(format!(
        "scafra-build-graph-replacement-{}",
        std::process::id()
    ));
    fs::create_dir_all(&target).expect("temporary cargo target should be creatable");
    let target = TemporaryTarget(target);
    let output = Command::new("cargo")
        .args([
            "check",
            "--tests",
            "--offline",
            "--color",
            "never",
            "--manifest-path",
        ])
        .arg(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/wrong_replacement/Cargo.toml"),
        )
        .env("CARGO_TARGET_DIR", &target.0)
        .output()
        .expect("could not check the replacement fixture");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "the fixture compiled");
    assert!(
        stderr.contains("the application graph has no component of type `")
            && stderr.contains("String`"),
        "{stderr}"
    );
}
