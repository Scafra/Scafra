//! What a profile for production does not start with.

use crate::ScafraConfig;

/// Choices that are fine on a computer for development only. Each line names
/// the key.
#[allow(unused_mut, unused_variables)]
pub(crate) fn production_problems(config: &ScafraConfig) -> Vec<String> {
    let mut problems = Vec::new();
    #[cfg(feature = "bootui")]
    if config.bootui.enabled {
        problems.push("bootui.enabled: the Boot UI is for development".to_owned());
    }
    #[cfg(feature = "security")]
    if config.security.enabled {
        let security = &config.security;
        if security.session.enabled {
            if !security.session.secure {
                problems.push(
                    "security.session.secure: the cookie must only be sent over HTTPS".to_owned(),
                );
            }
            if config
                .server
                .cors
                .allowed_origins
                .iter()
                .any(|origin| origin == "*")
            {
                problems.push(
                    "server.cors.allowed_origins: name the sites instead of `*`, because logins are in cookies"
                        .to_owned(),
                );
            }
        }
        let secrets = [
            ("security.bearer_token", &security.bearer_token, 16),
            ("security.basic.password", &security.basic.password, 12),
            ("security.jwt.secret", &security.jwt.secret, 32),
        ];
        for (key, secret, least) in secrets {
            let Some(secret) = secret else { continue };
            if secret.len() < least {
                problems.push(format!("{key}: use at least {least} characters"));
            } else if is_placeholder(secret) {
                problems.push(format!("{key}: this looks like a value for development"));
            }
        }
    }
    problems
}

#[cfg(feature = "security")]
fn is_placeholder(secret: &str) -> bool {
    let secret = secret.to_lowercase();
    [
        "changeme",
        "change-me",
        "change_me",
        "password",
        "secret",
        "example",
        "only-for",
        "development",
        "insecure",
        "default",
    ]
    .iter()
    .any(|word| secret.contains(word))
        || secret
            .chars()
            .collect::<std::collections::HashSet<_>>()
            .len()
            < 5
}

/// Profiles whose files hold settings for a computer of a developer, such as
/// the bearer token `dev-token` of a new project.
const DEVELOPMENT_PROFILES: [&str; 4] = ["dev", "development", "local", "test"];

/// `dev`, and also `Dev`, `dev-eu` or `local_docker`.
fn is_development(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    DEVELOPMENT_PROFILES.iter().any(|profile| {
        name.strip_prefix(profile)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(['-', '_', '.']))
    })
}

/// What the selected profiles say about this run.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct ProfileReport {
    /// Printed, and the program starts.
    pub(crate) warnings: Vec<String>,
    /// The program does not start.
    pub(crate) problems: Vec<String>,
}

/// Checks the profiles before anything starts.
///
/// - A profile without a file of its own is most likely misspelled, such as
///   `SCAFRA_PROFILE=prodution`. It is reported, and the program starts.
/// - A release build does not run with a profile for development that only a
///   file selected (`scafra.profiles.active: dev`): its settings, such as a
///   bearer token for development, would be accepted in an environment that
///   simply forgot `SCAFRA_PROFILE`. Choosing it for the run, with
///   `SCAFRA_PROFILE=dev`, is allowed, with a warning.
///
/// `startup.warn_missing_profile_file` and
/// `startup.allow_development_profile_in_release` turn these off. `release` is
/// whether this is a release build.
pub(crate) fn check_profiles(
    loader: &scafra_config::ConfigLoader,
    startup: &scafra_config::StartupConfig,
    release: bool,
) -> ProfileReport {
    let (Ok(active), Ok(explicit)) = (loader.active_profile(), loader.explicit_profile()) else {
        // The configuration reports why it cannot be read.
        return ProfileReport::default();
    };
    let names = active
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty() && *name != "default")
        .collect::<Vec<_>>();
    let directory = loader.configuration_root();
    let available = profile_files(&directory);
    let mut report = ProfileReport::default();
    for name in names.iter().filter(|_| startup.warn_missing_profile_file) {
        if !available.iter().any(|file| file == name) {
            let suggestion = scafra_config::closest(name, available.iter().map(String::as_str))
                .map(|close| format!("; did you mean `{close}`?"))
                .unwrap_or_default();
            report.warnings.push(format!(
                "the profile `{name}` has no file `application-{name}.yaml` (or .yml, .toml, .properties) in `{}`, so only the settings for every profile are used{suggestion}",
                directory.display()
            ));
        }
    }
    let development = names
        .iter()
        .copied()
        .filter(|name| is_development(name))
        .collect::<Vec<_>>();
    if development.is_empty() || !release {
        return report;
    }
    let listed = development
        .iter()
        .map(|name| format!("`{name}`"))
        .collect::<Vec<_>>()
        .join(", ");
    if explicit.is_some() || startup.allow_development_profile_in_release {
        report.warnings.push(format!(
            "this is a release build, and it runs with the profile {listed}, which is for development"
        ));
    } else {
        report.problems.push(format!(
            "scafra.profiles.active: this is a release build, and the configuration file selects the profile {listed}, which is for development; its settings, such as a bearer token for development, would be accepted. Set the profile of this environment, such as SCAFRA_PROFILE=production, or SCAFRA_PROFILE={} to run with the settings for development anyway. `startup.allow_development_profile_in_release: true` allows it always",
            development[0]
        ));
    }
    report
}

/// The names of the profiles that have a file, such as `dev` for
/// `application-dev.yaml`.
fn profile_files(directory: &std::path::Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return Vec::new();
    };
    let mut names = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let (stem, extension) = name.rsplit_once('.')?;
            if !matches!(extension, "yaml" | "yml" | "toml" | "properties") {
                return None;
            }
            stem.strip_prefix("application-")
                .filter(|profile| !profile.is_empty())
                .map(str::to_owned)
        })
        .collect::<Vec<_>>();
    names.sort();
    names.dedup();
    names
}

#[cfg(test)]
mod profile_tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct Directory(std::path::PathBuf);

    impl Directory {
        fn new(files: &[(&str, &str)]) -> Self {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../target/profile-check-tests")
                .join(format!("{}-{id}", std::process::id()));
            std::fs::create_dir_all(&path).unwrap();
            for (name, text) in files {
                std::fs::write(path.join(name), text).unwrap();
            }
            Self(path)
        }
    }

    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn defaults() -> scafra_config::StartupConfig {
        scafra_config::StartupConfig::default()
    }

    #[test]
    fn a_profile_without_a_file_is_reported_with_the_closest_name() {
        let directory = Directory::new(&[
            ("application.yaml", "server:\n  port: 8080\n"),
            ("application-production.yaml", "server:\n  host: 0.0.0.0\n"),
        ]);
        let loader = scafra_config::ConfigLoader::new()
            .config_dir(&directory.0)
            .profile("prodution");
        let report = check_profiles(&loader, &defaults(), true);
        assert!(report.problems.is_empty(), "{report:?}");
        assert_eq!(report.warnings.len(), 1, "{report:?}");
        assert!(report.warnings[0].contains("`prodution`"), "{report:?}");
        assert!(
            report.warnings[0].contains("did you mean `production`?"),
            "{report:?}"
        );

        // `startup.warn_missing_profile_file: false`
        let quiet = scafra_config::StartupConfig {
            warn_missing_profile_file: false,
            ..defaults()
        };
        assert_eq!(
            check_profiles(&loader, &quiet, true),
            ProfileReport::default()
        );

        let loader = scafra_config::ConfigLoader::new()
            .config_dir(&directory.0)
            .profile("production");
        assert_eq!(
            check_profiles(&loader, &defaults(), true),
            ProfileReport::default()
        );
    }

    #[test]
    fn development_profiles_are_found_in_any_spelling() {
        for name in [
            "dev",
            "Dev",
            "DEV",
            "dev-eu",
            "local_docker",
            "test.ci",
            "development",
        ] {
            assert!(is_development(name), "{name}");
        }
        for name in ["production", "devops", "staging", "testing2"] {
            assert!(!is_development(name), "{name}");
        }
    }

    #[test]
    fn a_development_profile_from_a_file_does_not_start_a_release_build() {
        let directory = Directory::new(&[
            (
                "application.yaml",
                "scafra:\n  profiles:\n    active: dev\n",
            ),
            ("application-dev.yaml", "server:\n  port: 8081\n"),
        ]);
        let selected_by_file = scafra_config::ConfigLoader::new().config_dir(&directory.0);
        let chosen = scafra_config::ConfigLoader::new()
            .config_dir(&directory.0)
            .profile("dev");

        // A debug build says nothing.
        for loader in [&selected_by_file, &chosen] {
            assert_eq!(
                check_profiles(loader, &defaults(), false),
                ProfileReport::default()
            );
        }

        // A release build: the default refuses what only the file selected.
        let from_file = check_profiles(&selected_by_file, &defaults(), true);
        assert!(from_file.warnings.is_empty(), "{from_file:?}");
        assert_eq!(from_file.problems.len(), 1, "{from_file:?}");
        assert!(
            from_file.problems[0].contains("SCAFRA_PROFILE=production"),
            "{from_file:?}"
        );
        // Both ways out: the variable, and the key.
        assert!(
            from_file.problems[0].contains("SCAFRA_PROFILE=dev"),
            "{from_file:?}"
        );
        assert!(
            from_file.problems[0].contains("startup.allow_development_profile_in_release: true"),
            "{from_file:?}"
        );
        let from_run = check_profiles(&chosen, &defaults(), true);
        assert!(from_run.problems.is_empty(), "{from_run:?}");
        assert_eq!(from_run.warnings.len(), 1, "{from_run:?}");

        // `startup.allow_development_profile_in_release: true` only warns.
        let allowed = scafra_config::StartupConfig {
            allow_development_profile_in_release: true,
            ..defaults()
        };
        let report = check_profiles(&selected_by_file, &allowed, true);
        assert!(report.problems.is_empty(), "{report:?}");
        assert_eq!(report.warnings.len(), 1, "{report:?}");
    }
}

#[cfg(all(test, feature = "security"))]
mod tests {
    use super::*;

    #[test]
    fn values_for_development_are_found() {
        let mut config = ScafraConfig::default();
        assert!(production_problems(&config).is_empty());
        config.security.enabled = true;
        config.security.session.enabled = true;
        config.security.session.secure = false;
        config.server.cors.allowed_origins = vec!["*".to_owned()];
        config.security.jwt.secret = Some("0123456789-this-is-my-secret-key-0123".to_owned());
        config.security.basic.password = Some("short".to_owned());
        config.security.bearer_token = Some("hT5-pq9_LwR2-Zx7vN".to_owned());
        let problems = production_problems(&config).join("\n");
        for key in [
            "session.secure",
            "cors.allowed_origins",
            "jwt.secret",
            "basic.password",
        ] {
            assert!(problems.contains(key), "{key} in {problems}");
        }
        assert!(!problems.contains("bearer_token"), "{problems}");
    }
}
