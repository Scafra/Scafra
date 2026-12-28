use std::{
    fs,
    path::{Path, PathBuf},
    process,
    time::{SystemTime, UNIX_EPOCH},
};

use clap::Parser;

use crate::{
    ci::Ci,
    cli::{ApplicationKind, Capability, Cli, CommandKind},
    filesystem::{
        escape_toml_basic_string, local_dependency, manifest_path, normalize_package_name,
        package_name, resolve_poll_interval,
    },
    generator::{create_project, publish_staging_directory},
    templates::STANDARD_DIRECTORIES,
};

#[test]
fn defaults_new_to_web() {
    let cli = Cli::try_parse_from(["scafra", "new", "my-app"]).unwrap();
    assert!(matches!(cli.command, CommandKind::New { kind: None, .. }));
    let (_, kind) = answer(Some("my-app"), "").unwrap();
    assert_eq!(kind, ApplicationKind::Web);
}

fn answer(name: Option<&str>, input: &str) -> anyhow::Result<(PathBuf, ApplicationKind)> {
    crate::commands::complete(
        name.map(PathBuf::from),
        None,
        true,
        &mut input.as_bytes(),
        &mut Vec::new(),
    )
}

#[test]
fn new_asks_for_the_name_and_the_kind() {
    let (name, kind) = answer(None, "\nshop\n\n").unwrap();
    assert_eq!((name, kind), (PathBuf::from("shop"), ApplicationKind::Crud));
    assert_eq!(
        answer(None, "shop\n99\n3\n").unwrap().1,
        ApplicationKind::Api
    );
    assert_eq!(
        answer(None, "shop\nservice\n").unwrap().1,
        ApplicationKind::Service
    );
    assert!(answer(None, "shop\n").is_err());
    let script = crate::commands::complete(None, None, false, &mut &b""[..], &mut Vec::new());
    assert!(script.unwrap_err().to_string().contains("scafra new"));
}

#[test]
fn accepts_microservice_as_service_alias() {
    let cli = Cli::try_parse_from(["scafra", "new", "my-app", "--kind", "microservice"]).unwrap();
    assert!(matches!(
        cli.command,
        CommandKind::New {
            kind: Some(ApplicationKind::Service),
            ..
        }
    ));
}

#[test]
fn dev_accepts_one_explicit_configuration_selector() {
    let config_dir = PathBuf::from("/etc/scafra/config");
    let cli = Cli::try_parse_from([
        "scafra",
        "dev",
        "--config-dir",
        config_dir.to_str().unwrap(),
    ])
    .unwrap();
    assert!(matches!(
        cli.command,
        CommandKind::Dev {
            config_dir: Some(path),
            config_file: None,
            poll_interval_ms: None,
            hot: false,
        } if path == config_dir
    ));

    assert!(Cli::try_parse_from([
        "scafra",
        "dev",
        "--config-dir",
        "/etc/scafra/config",
        "--config-file",
        "/etc/scafra/application.yaml",
    ])
    .is_err());
}

#[test]
fn development_poll_interval_has_validated_precedence_and_redacted_errors() {
    use std::{ffi::OsStr, time::Duration};
    assert_eq!(
        resolve_poll_interval(None, None).unwrap(),
        Duration::from_millis(500)
    );
    assert_eq!(
        resolve_poll_interval(None, Some(OsStr::new("750"))).unwrap(),
        Duration::from_millis(750)
    );
    assert_eq!(
        resolve_poll_interval(Some("100"), Some(OsStr::new("secret-value"))).unwrap(),
        Duration::from_millis(100)
    );
    assert_eq!(
        resolve_poll_interval(Some("60000"), None).unwrap(),
        Duration::from_secs(60)
    );
    for invalid in [
        "0",
        "99",
        "60001",
        "-1",
        "18446744073709551616",
        "secret-value",
    ] {
        for error in [
            resolve_poll_interval(Some(invalid), None).unwrap_err(),
            resolve_poll_interval(None, Some(OsStr::new(invalid))).unwrap_err(),
        ] {
            assert_eq!(
                error.to_string(),
                "dev poll interval must be an integer between 100 and 60000 milliseconds"
            );
        }
    }
    let cli = Cli::try_parse_from(["scafra", "dev", "--poll-interval-ms", "750"]).unwrap();
    assert!(
        matches!(cli.command, CommandKind::Dev { poll_interval_ms: Some(value), .. } if value == "750")
    );
}

#[test]
fn generated_configuration_exposes_runtime_resource_defaults() {
    let root = test_directory("runtime-defaults");
    create_project(&root, ApplicationKind::Web, &[], Ci::None, None).unwrap();
    let config = fs::read_to_string(root.join("src/resources/application.yaml")).unwrap();
    for setting in [
        "timeout: 30",
        "max_request_body_bytes: 1048576",
        "header_read_timeout_seconds: 10",
        "idle_timeout_seconds: 60",
        "max_connections: 10000",
        "max_header_bytes: 32768",
        "http1_keep_alive: true",
        "grace_period_seconds: 30",
        "force_after_grace: true",
    ] {
        assert!(config.contains(setting), "missing {setting}");
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn normalizes_destination_name_for_cargo() {
    assert_eq!(normalize_package_name("billing-api"), "billing_api");
    assert_eq!(normalize_package_name("123 catalog"), "_123_catalog");
    assert_eq!(normalize_package_name("café"), "caf_");
}

#[test]
fn rejects_destination_without_a_final_component() {
    assert!(package_name(Path::new("")).is_err());
}

#[cfg(unix)]
#[test]
fn rejects_destination_with_a_non_utf8_final_component() {
    use std::os::unix::ffi::OsStringExt;

    let path = PathBuf::from(std::ffi::OsString::from_vec(vec![b'g', 0x80]));
    let error = package_name(&path).unwrap_err();

    assert!(error
        .to_string()
        .contains("project path must end in a valid UTF-8 directory name"));
}

#[test]
fn reports_destination_metadata_errors_before_generation() {
    let error = create_project(
        Path::new("invalid\0destination"),
        ApplicationKind::Web,
        &[],
        Ci::None,
        None,
    )
    .unwrap_err();
    assert!(error.to_string().contains("could not inspect destination"));
}

#[cfg(unix)]
#[test]
fn refuses_to_follow_a_dangling_destination_symlink() {
    use std::os::unix::fs::symlink;

    let root = test_directory("dangling-symlink");
    fs::create_dir_all(&root).unwrap();
    let destination = root.join("generated");
    let target = root.join("missing-target");
    symlink(&target, &destination).unwrap();

    let error =
        create_project(&destination, ApplicationKind::Web, &[], Ci::None, None).unwrap_err();

    assert!(error
        .to_string()
        .contains("refusing to overwrite existing path"));
    assert!(!target.exists());
    assert!(fs::symlink_metadata(&destination)
        .unwrap()
        .file_type()
        .is_symlink());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn serializes_relative_manifest_paths_portably() {
    assert_eq!(
        manifest_path(Path::new("../crates/scafra-build")).unwrap(),
        "../crates/scafra-build"
    );

    let path_with_quote = Path::new("../crates/scafra\"");
    assert_eq!(
        manifest_path(path_with_quote).unwrap(),
        format!("../crates/scafra{}", "\\\"")
    );
    assert_eq!(escape_toml_basic_string("\\"), "\\\\");
    assert!(manifest_path(Path::new("/absolute/path")).is_err());
}

#[test]
fn keeps_published_dependency_fallback_when_checkout_crate_is_missing() {
    assert!(
        local_dependency(Path::new("/tmp/generated-app"), "not-an-scafra-crate")
            .unwrap()
            .is_none()
    );
}

/// On macOS the temporary folder is behind a link (`/var` to `/private/var`).
/// The path to a local crate must lead there from the folder the link names.
#[cfg(unix)]
#[test]
fn local_dependency_path_leads_to_the_crate_from_behind_a_link() {
    let root = test_directory("linked-project");
    // Deeper than the link, like `/private/var` and `/var`.
    let real = root.join("private").join("real");
    fs::create_dir_all(&real).unwrap();
    let link = root.join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let project = link.join("deeper").join("generated-app");

    let line = local_dependency(&project, "scafra").unwrap().unwrap();
    let written = line
        .strip_prefix("scafra = { path = \"")
        .and_then(|rest| rest.strip_suffix("\" }"))
        .unwrap();
    fs::create_dir_all(&project).unwrap();
    // The file system follows the link at `..`.
    let followed = project.join(written).join("Cargo.toml");
    assert!(followed.is_file(), "{} from {line}", followed.display());
    // Cargo does not: it removes a `..` with the name before it.
    let mut counted = PathBuf::new();
    for part in project.join(written).join("Cargo.toml").components() {
        match part {
            std::path::Component::ParentDir => {
                counted.pop();
            }
            part => counted.push(part),
        }
    }
    assert!(counted.is_file(), "{} from {line}", counted.display());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn generates_each_fixed_starter_shape() {
    let root = test_directory("shapes");
    for kind in [
        ApplicationKind::Web,
        ApplicationKind::Api,
        ApplicationKind::Service,
        ApplicationKind::Monolith,
    ] {
        let project = root.join(kind.as_str());
        create_project(&project, kind, &[], Ci::None, None).unwrap();

        for directory in STANDARD_DIRECTORIES {
            assert!(project.join(directory).is_dir(), "missing {directory}");
        }
        assert!(project.join("Cargo.toml").is_file());
        assert!(project.join("build.rs").is_file());
        assert!(project.join("src/resources/application.yaml").is_file());
        assert!(project.join("src/main.rs").is_file());
        // `git add .` must not take the build.
        assert_eq!(
            fs::read_to_string(project.join(".gitignore")).unwrap(),
            "/target\n"
        );
    }

    let web_manifest = fs::read_to_string(root.join("web/Cargo.toml")).unwrap();
    assert!(!web_manifest.contains("serde ="));
    assert!(web_manifest.contains("default-features = false, features = [\"mimalloc\", \"web\"]"));
    assert!(web_manifest.contains("[profile.release]\nlto = \"fat\"\ncodegen-units = 1"));
    assert!(
        fs::read_to_string(root.join("web/src/main/controllers/hello_controller.rs"))
            .unwrap()
            .contains("/hello/{name}")
    );
    // `scafra upgrade` would ask for the new name otherwise.
    let prefix = fs::read_to_string(root.join("web/src/main/beans/greeting_prefix.rs")).unwrap();
    assert!(prefix.contains("#[provides]") && !prefix.contains("#[bean]"));

    let api_manifest = fs::read_to_string(root.join("api/Cargo.toml")).unwrap();
    assert!(api_manifest.contains("serde = { version = \"1\", features = [\"derive\"] }"));
    assert!(
        fs::read_to_string(root.join("api/src/main/controllers/greeting_controller.rs"))
            .unwrap()
            .contains("/greetings/{name}")
    );
    assert!(
        fs::read_to_string(root.join("service/src/main/controllers/health_controller.rs"))
            .unwrap()
            .contains("/health")
    );
    assert!(root
        .join("monolith/src/main/modules/catalog/catalog_controller.rs")
        .is_file());

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn refuses_to_overwrite_existing_destination() {
    let path = test_directory("existing");
    fs::create_dir_all(&path).unwrap();
    let error = create_project(&path, ApplicationKind::Web, &[], Ci::None, None).unwrap_err();
    assert!(error
        .to_string()
        .contains("refusing to overwrite existing path"));
    fs::remove_dir_all(path).unwrap();
}

#[test]
fn atomic_publish_preserves_destination_created_after_preflight() {
    let root = test_directory("publish-race");
    let staging = root.join("generated.scafra-tmp");
    let destination = root.join("generated");
    fs::create_dir_all(&staging).unwrap();
    fs::write(staging.join("project.txt"), "generated project").unwrap();

    crate::filesystem::ensure_destination_available(&destination).unwrap();
    fs::create_dir(&destination).unwrap();
    fs::write(destination.join("sentinel.txt"), "keep me").unwrap();

    assert!(publish_staging_directory(&staging, &destination).is_err());
    assert_eq!(
        fs::read_to_string(destination.join("sentinel.txt")).unwrap(),
        "keep me"
    );
    assert_eq!(
        fs::read_to_string(staging.join("project.txt")).unwrap(),
        "generated project"
    );

    fs::remove_dir_all(root).unwrap();
}

fn test_directory(name: &str) -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!("scafra-cli-{name}-{}-{nonce}", process::id()))
}

#[test]
fn accepts_only_documented_optional_capabilities() {
    let cli =
        Cli::try_parse_from(["scafra", "new", "api", "--features", "security,actuator"]).unwrap();
    match cli.command {
        CommandKind::New { features, .. } => {
            assert_eq!(features, vec![Capability::Security, Capability::Actuator])
        }
        _ => panic!("expected project generation"),
    }
    assert!(Cli::try_parse_from(["scafra", "new", "api", "--features", "unknown"]).is_err());
}

#[test]
fn security_starters_enable_enforcement_and_require_external_credentials() {
    let root = test_directory("features");
    for capability in [
        Capability::Security,
        Capability::Jwt,
        Capability::Jwks,
        Capability::Standard,
    ] {
        let project = root.join(capability.as_str());
        create_project(
            &project,
            ApplicationKind::Api,
            &[capability],
            Ci::None,
            None,
        )
        .unwrap();
        let manifest = fs::read_to_string(project.join("Cargo.toml")).unwrap();
        let config = fs::read_to_string(project.join("src/resources/application.yaml")).unwrap();
        assert!(manifest.contains("default-features = false"));
        assert!(manifest.contains(&format!("\"{}\"", capability.as_str())));
        assert!(manifest.contains("\"web\""));
        assert!(config.contains("security:\n  enabled: true\n"));
        assert_eq!(
            config.contains("jwt:\n    enabled: true"),
            capability != Capability::Security
        );
        assert!(!config.contains("secret:"));
        assert!(!config.contains("bearer_token:"));
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn the_schema_is_found_from_the_folder_of_the_configuration() {
    let reference = crate::commands::schema_reference;
    assert_eq!(
        reference(
            Path::new("./src/resources/application.yaml"),
            Path::new("scafra.schema.json")
        ),
        "../../scafra.schema.json"
    );
    assert_eq!(
        reference(
            Path::new("./application.yaml"),
            Path::new("scafra.schema.json")
        ),
        "scafra.schema.json"
    );
    assert_eq!(
        reference(
            Path::new("src/resources/application.yaml"),
            Path::new("src/resources/scafra.schema.json")
        ),
        "scafra.schema.json"
    );
}

#[cfg(unix)]
#[test]
fn only_a_closed_output_is_quiet() {
    assert!(crate::is_closed_output_panic(
        "failed printing to stdout: Broken pipe (os error 32)"
    ));
    assert!(!crate::is_closed_output_panic(
        "failed printing to stdout: No space left on device (os error 28)"
    ));
    assert!(!crate::is_closed_output_panic("Broken pipe (os error 32)"));
}

#[test]
fn the_commands_in_agents_md_are_accepted() {
    let agents = include_str!("../templates/AGENTS.md");
    let commands = agents
        .lines()
        .filter_map(|line| line.strip_prefix("| `scafra "))
        .filter_map(|rest| rest.split('`').next())
        .map(|command| command.replace("<part>", "sqlite"))
        .collect::<Vec<_>>();
    assert!(commands.iter().any(|command| command == "expand"));
    for command in commands {
        let arguments = std::iter::once("scafra").chain(command.split_whitespace());
        assert!(
            Cli::try_parse_from(arguments).is_ok(),
            "`scafra {command}` in AGENTS.md is not a command"
        );
    }
}
