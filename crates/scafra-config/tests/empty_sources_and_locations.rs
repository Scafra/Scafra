//! Empty files and sections, and where a reported problem is.

use scafra_config::{ConfigError, ConfigLoader, LoginExpiry, ScafraConfig, UnknownCommands};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Case {
    directory: PathBuf,
    prefix: String,
    variables: Vec<String>,
}

impl Case {
    fn new() -> Self {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/empty-sources-tests")
            .join(format!("{}-{id}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        Self {
            directory,
            prefix: format!("EMPTY201_{}_{id}", std::process::id()),
            variables: Vec::new(),
        }
    }

    fn loader(&self) -> ConfigLoader {
        ConfigLoader::new()
            .config_dir(&self.directory)
            .env_prefix(&self.prefix)
    }

    fn write(&self, name: &str, text: &str) {
        fs::write(self.directory.join(name), text).unwrap();
    }

    fn variable(&mut self, suffix: &str, value: &str) -> String {
        let key = format!("{}_{suffix}", self.prefix);
        std::env::set_var(&key, value);
        self.variables.push(key.clone());
        key
    }

    fn load(&self) -> Result<ScafraConfig, ConfigError> {
        self.loader().load_validated::<ScafraConfig>()
    }
}

impl Drop for Case {
    fn drop(&mut self) {
        for variable in &self.variables {
            std::env::remove_var(variable);
        }
        let _ = fs::remove_dir_all(&self.directory);
    }
}

#[test]
fn an_empty_or_comment_only_file_has_no_values_next_to_the_environment() {
    for text in ["", "# Nothing here yet.\n", "---\n# Only a comment.\n"] {
        let mut case = Case::new();
        case.write("application.yaml", text);
        case.variable("SERVER_PORT", "9123");
        let config = case
            .load()
            .unwrap_or_else(|error| panic!("{text:?}: {error}"));
        assert_eq!(config.server.port, 9123, "{text:?}");
        assert_eq!(config.server.host, "127.0.0.1", "{text:?}");
    }
}

#[test]
fn an_empty_section_keeps_its_defaults_and_takes_the_environment() {
    let mut case = Case::new();
    case.write("application.yaml", "server:\nlogging:\n");
    case.variable("SERVER_PORT", "9124");
    let config = case.load().unwrap();
    assert_eq!(config.server.port, 9124);
    assert_eq!(config.server.host, "127.0.0.1");
    assert_eq!(config.server.request_timeout_seconds, Some(30));
}

#[test]
fn an_empty_profile_file_keeps_the_values_of_the_base_file() {
    for profile_text in ["", "# For later.\n", "server:\n"] {
        let mut case = Case::new();
        case.write(
            "application.yaml",
            "scafra:\n  profiles:\n    active: dev\nserver:\n  host: 0.0.0.0\n",
        );
        case.write("application-dev.yaml", profile_text);
        case.variable("SERVER_PORT", "9125");
        let config = case
            .load()
            .unwrap_or_else(|error| panic!("{profile_text:?}: {error}"));
        assert_eq!(config.server.port, 9125, "{profile_text:?}");
        assert_eq!(config.server.host, "0.0.0.0", "{profile_text:?}");
    }
}

#[test]
fn a_null_still_clears_a_value_that_is_not_a_section() {
    let case = Case::new();
    case.write(
        "application.yaml",
        "scafra:\n  profiles:\n    active: dev\nserver:\n  timeout: 45\n",
    );
    case.write("application-dev.yaml", "server:\n  timeout: ~\n");
    assert_eq!(case.load().unwrap().server.request_timeout_seconds, None);
}

#[test]
fn a_value_of_the_wrong_type_names_the_line_of_the_file() {
    let case = Case::new();
    case.write(
        "application.yaml",
        "# The server.\nserver:\n  host: 127.0.0.1\n  port: not-a-number\n",
    );
    let rendered = case.load().unwrap_err().to_string();
    assert!(rendered.contains("server.port"), "{rendered}");
    assert!(rendered.contains("application.yaml:4`"), "{rendered}");
    assert!(!rendered.contains("not-a-number"), "{rendered}");

    let case = Case::new();
    case.write(
        "application.toml",
        "[server]\nhost = \"127.0.0.1\"\nport = \"x\"\n",
    );
    let rendered = case.load().unwrap_err().to_string();
    assert!(rendered.contains("application.toml:3`"), "{rendered}");

    let case = Case::new();
    case.write(
        "application.properties",
        "server.host=127.0.0.1\nserver.port=x\n",
    );
    let rendered = case.load().unwrap_err().to_string();
    assert!(rendered.contains("application.properties:2`"), "{rendered}");
}

#[test]
fn a_key_that_appears_twice_names_its_second_line() {
    let case = Case::new();
    case.write(
        "application.yaml",
        "server:\n  port: 1\n  host: 127.0.0.1\n  port: 2\n",
    );
    let rendered = case.load().unwrap_err().to_string();
    assert!(rendered.contains("at line 4 (`port`)"), "{rendered}");
    assert!(rendered.contains("a key appears twice"), "{rendered}");

    let case = Case::new();
    case.write(
        "application.yaml",
        "# Settings.\nserver:\n  port: 1\nlogging:\n  level: info\nserver:\n  host: 127.0.0.1\n",
    );
    let rendered = case.load().unwrap_err().to_string();
    assert!(rendered.contains("at line 6 (`server`)"), "{rendered}");
}

#[test]
fn a_timeout_out_of_range_is_reported_with_the_name_in_the_file() {
    let case = Case::new();
    case.write("application.yaml", "server:\n  timeout: 0\n");
    let error = case.load().unwrap_err();
    let details = error.report().join("\n");
    assert!(details.contains("server.timeout"), "{details}");
    assert!(!details.contains("request_timeout_seconds"), "{details}");
}

#[test]
fn a_value_out_of_range_names_the_line_of_the_file() {
    let case = Case::new();
    case.write("application.yaml", "# The server.\nserver:\n  timeout: 0\n");
    let details = case.load().unwrap_err().report().join("\n");
    assert!(
        details.contains("`server.timeout` from `")
            && details.contains("application.yaml:3`: must be between"),
        "{details}"
    );

    // In a flow mapping, the line of the section.
    let case = Case::new();
    case.write(
        "application.yaml",
        "# The server.\nlogging: { level: info }\nserver: { timeout: 0 }\n",
    );
    let details = case.load().unwrap_err().report().join("\n");
    assert!(
        details.contains("application.yaml:3`: must be between"),
        "{details}"
    );

    let case = Case::new();
    case.write("application.toml", "[server]\nport = 9001\ntimeout = 0\n");
    let details = case.load().unwrap_err().report().join("\n");
    assert!(details.contains("application.toml:3`"), "{details}");

    // A profile file that sets the value is the one that is named.
    let case = Case::new();
    case.write(
        "application.yaml",
        "scafra:\n  profiles:\n    active: dev\nserver:\n  timeout: 30\n",
    );
    case.write(
        "application-dev.yaml",
        "server:\n  port: 9002\n  timeout: 0\n",
    );
    let details = case.load().unwrap_err().report().join("\n");
    assert!(details.contains("application-dev.yaml:3`"), "{details}");

    // The environment is not a file and keeps the short form.
    let mut case = Case::new();
    case.variable("SERVER_TIMEOUT", "0");
    let details = case.load().unwrap_err().report().join("\n");
    assert!(
        details.starts_with("server.timeout: must be between"),
        "{details}"
    );
}

#[test]
fn an_unknown_key_names_the_line_of_the_file() {
    let case = Case::new();
    case.write(
        "application.yaml",
        "# The server.\nserver:\n  port: 9001\n  potr: 1\nservr: {port: 1}\n",
    );
    let unknown = case.loader().framework().unknown_keys().unwrap();
    let sources = unknown
        .iter()
        .map(|unknown| (unknown.key.as_str(), unknown.source.as_str()))
        .collect::<Vec<_>>();
    assert_eq!(sources.len(), 2, "{sources:?}");
    assert!(
        sources[0].0 == "server.potr" && sources[0].1.ends_with("application.yaml:4"),
        "{sources:?}"
    );
    // In a flow mapping, the line of the section.
    assert!(
        sources[1].0 == "servr.port" && sources[1].1.ends_with("application.yaml:5"),
        "{sources:?}"
    );
    assert!(
        unknown[0]
            .to_string()
            .contains("application.yaml:4` is unknown"),
        "{}",
        unknown[0]
    );

    let case = Case::new();
    case.write("application.toml", "[server]\nport = 9001\npotr = 1\n");
    let unknown = case.loader().framework().unknown_keys().unwrap();
    assert!(
        unknown[0].source.ends_with("application.toml:3"),
        "{unknown:?}"
    );

    let case = Case::new();
    case.write(
        "application.properties",
        "server.port=9001\nserver.potr=1\n",
    );
    let unknown = case.loader().framework().unknown_keys().unwrap();
    assert!(
        unknown[0].source.ends_with("application.properties:2"),
        "{unknown:?}"
    );
}

#[test]
fn an_unknown_environment_variable_is_named_in_full() {
    let mut case = Case::new();
    let name = case.variable("SERVER_PROT", "9000");
    let rendered = case.load().unwrap_err().to_string();
    assert!(rendered.contains(&format!("`{name}`")), "{rendered}");
    assert!(!rendered.contains("9000"), "{rendered}");
}

#[derive(Debug, Default, serde::Deserialize, serde::Serialize)]
#[serde(default)]
struct Application {
    clients: std::collections::BTreeMap<String, Client>,
}

#[derive(Debug, Default, serde::Deserialize, serde::Serialize)]
#[serde(default)]
struct Client {
    url: Option<String>,
    timeout_ms: u64,
}

#[test]
fn a_variable_for_a_named_entry_suggests_double_underscores() {
    let clients =
        "clients:\n  lager:\n    url: http://lager\n  lager_v2:\n    url: http://lager2\n";
    for (suffix, suggestion) in [
        ("CLIENTS_LAGER_URL", "CLIENTS__LAGER__URL"),
        ("CLIENTS_LAGER_TIMEOUT_MS", "CLIENTS__LAGER__TIMEOUT_MS"),
        ("CLIENTS_LAGER_V2_URL", "CLIENTS__LAGER_V2__URL"),
    ] {
        let mut case = Case::new();
        case.write("application.yaml", clients);
        let name = case.variable(suffix, "http://secret-host");
        let rendered = case.loader().load::<Application>().unwrap_err().to_string();
        let suggested = format!("{}_{suggestion}", case.prefix);
        assert!(rendered.contains(&format!("`{name}`")), "{rendered}");
        assert!(
            rendered.contains(&format!("did you mean `{suggested}`?")),
            "{rendered}"
        );
        assert!(!rendered.contains("secret-host"), "{rendered}");

        // The suggestion is read.
        std::env::remove_var(&name);
        let value = if suffix.ends_with("URL") {
            "http://read"
        } else {
            "9"
        };
        case.variable(suggestion, value);
        let loaded = case.loader().load::<Application>().unwrap();
        let client = &loaded.clients[if suffix.contains("V2") {
            "lager_v2"
        } else {
            "lager"
        }];
        assert!(
            client.url.as_deref() == Some("http://read") || client.timeout_ms == 9,
            "{loaded:?}"
        );
    }

    // An entry that no file names gives no guess.
    let mut case = Case::new();
    case.variable("CLIENTS_LAGER_URL", "http://lager");
    let rendered = case.loader().load::<Application>().unwrap_err().to_string();
    assert!(!rendered.contains("did you mean"), "{rendered}");
}

#[test]
fn kubernetes_service_links_are_not_settings() {
    let mut case = Case::new();
    case.variable("PORT", "tcp://10.0.0.7:8080");
    case.variable("PORT_8080_TCP", "tcp://10.0.0.7:8080");
    case.variable("PORT_8080_TCP_PROTO", "tcp");
    case.variable("PORT_8080_TCP_PORT", "8080");
    case.variable("PORT_8080_TCP_ADDR", "10.0.0.7");
    case.variable("SERVICE_HOST", "10.0.0.7");
    case.variable("SERVICE_PORT", "8080");
    case.variable("SERVICE_PORT_HTTP", "8080");
    let config = case.load().unwrap();
    assert_eq!(config.server.port, 8080);

    // A service whose name has more words, such as `scafra-api`.
    let mut case = Case::new();
    case.variable("API_PORT", "tcp://10.0.0.8:80");
    case.variable("API_PORT_80_TCP_ADDR", "10.0.0.8");
    case.variable("API_SERVICE_HOST", "10.0.0.8");
    case.variable("API_SERVICE_PORT", "80");
    assert_eq!(case.load().unwrap().server.port, 8080);

    // A name that only looks like one is still a mistake, and so is a port
    // number that was meant for `server.port`.
    for (suffix, value) in [
        ("PORT_HTTP", "8080"),
        ("PORT", "8080"),
        ("SEVER_PORT", "8080"),
    ] {
        let mut case = Case::new();
        let name = case.variable(suffix, value);
        let rendered = case.load().unwrap_err().to_string();
        assert!(rendered.contains(&format!("`{name}`")), "{rendered}");
    }
}

#[test]
fn service_links_are_reported_when_configured_so() {
    let mut case = Case::new();
    case.write(
        "application.yaml",
        "startup:\n  ignore_service_link_variables: false\n",
    );
    let name = case.variable("SERVICE_HOST", "10.0.0.7");
    let rendered = case.load().unwrap_err().to_string();
    assert!(rendered.contains(&format!("`{name}`")), "{rendered}");
}

#[test]
fn the_new_startup_and_data_keys_have_safe_defaults_and_can_be_set() {
    let case = Case::new();
    let config = case.load().unwrap();
    assert!(!config.startup.allow_development_profile_in_release);
    assert!(config.startup.warn_missing_profile_file);
    assert_eq!(
        config.startup.reject_unknown_commands,
        UnknownCommands::Typos
    );
    assert!(config.startup.ignore_service_link_variables);
    #[cfg(feature = "data")]
    {
        assert_eq!(config.data.log_error_detail, None);
        assert_eq!(config.data.logs_error_detail(), cfg!(debug_assertions));
    }

    let case = Case::new();
    let mut text = String::from(
        "startup:\n  allow_development_profile_in_release: true\n  warn_missing_profile_file: false\n  reject_unknown_commands: all\n  ignore_service_link_variables: false\n",
    );
    if cfg!(feature = "data") {
        text.push_str("data:\n  log_error_detail: false\n");
    }
    case.write("application.yaml", &text);
    let config = case.load().unwrap();
    assert!(config.startup.allow_development_profile_in_release);
    assert!(!config.startup.warn_missing_profile_file);
    assert_eq!(config.startup.reject_unknown_commands, UnknownCommands::All);
    assert!(!config.startup.ignore_service_link_variables);
    #[cfg(feature = "data")]
    assert!(!config.data.logs_error_detail());
}

#[test]
fn reject_unknown_commands_reads_none() {
    let case = Case::new();
    case.write(
        "application.yaml",
        "startup:\n  reject_unknown_commands: none\n",
    );
    assert_eq!(
        case.load().unwrap().startup.reject_unknown_commands,
        UnknownCommands::None
    );
    let case = Case::new();
    case.write(
        "application.yaml",
        "startup:\n  reject_unknown_commands: false\n",
    );
    assert!(case.load().is_err());
}

#[test]
fn open_sockets_end_with_their_login_unless_told_otherwise() {
    let case = Case::new();
    assert_eq!(case.load().unwrap().server.login_expiry, LoginExpiry::Close);
    for (text, expected) in [
        ("close", LoginExpiry::Close),
        ("forget", LoginExpiry::Forget),
    ] {
        let case = Case::new();
        case.write(
            "application.yaml",
            &format!("server:\n  login_expiry: {text}\n"),
        );
        assert_eq!(case.load().unwrap().server.login_expiry, expected);
    }
    let case = Case::new();
    case.write("application.yaml", "server:\n  login_expiry: keep\n");
    assert!(case.load().is_err(), "nothing keeps the user");
}
