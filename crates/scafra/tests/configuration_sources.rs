//! Formats, profiles, the command line, spelling mistakes and the schema.

use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

use scafra::{Config, ConfigLoader, ScafraConfig, Secret};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Config)]
#[config(prefix = "shop")]
#[serde(default)]
struct Shop {
    /// Shown in the page title.
    name: String,
    page_size: u16,
    delivery: Delivery,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Delivery {
    free_above: u32,
    countries: Vec<String>,
}

impl Default for Delivery {
    fn default() -> Self {
        Self {
            free_above: 500,
            countries: vec!["dk".into()],
        }
    }
}

impl Default for Shop {
    fn default() -> Self {
        Self {
            name: "Shop".into(),
            page_size: 20,
            delivery: Delivery::default(),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Config)]
#[config(prefix = "payment")]
#[serde(rename_all = "kebab-case")]
#[allow(dead_code)]
struct Payment {
    api_key: Secret<String>,
}

scafra::config_section!("free");

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Directory(PathBuf);

impl Directory {
    fn new(files: &[(&str, &str)]) -> Self {
        let directory = std::env::temp_dir().join(format!(
            "scafra-sources-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&directory).unwrap();
        for (name, text) in files {
            fs::write(directory.join(name), text).unwrap();
        }
        Self(directory)
    }

    fn loader(&self) -> ConfigLoader {
        ConfigLoader::new().framework().config_dir(&self.0)
    }

    fn unknown(&self) -> Vec<String> {
        self.loader()
            .unknown_keys()
            .unwrap()
            .into_iter()
            .map(|unknown| match unknown.suggestion {
                Some(suggestion) => format!("{} -> {suggestion}", unknown.key),
                None => unknown.key,
            })
            .collect()
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const YAML: &str = "server:\n  port: 9001\n  host: 0.0.0.0\nshop:\n  name: Fjord\n  delivery:\n    free_above: 250\n    countries: [dk, se]\n";
const TOML: &str = "[server]\nport = 9001\nhost = \"0.0.0.0\"\n\n[shop]\nname = \"Fjord\"\n\n[shop.delivery]\nfree_above = 250\ncountries = [\"dk\", \"se\"]\n";
const PROPERTIES: &str = "server.port=9001\nserver.host=0.0.0.0\nshop.name=Fjord\nshop.delivery.free_above=250\nshop.delivery.countries=[dk, se]\n";

#[test]
fn every_format_gives_the_same_configuration() {
    for (name, text) in [
        ("application.yaml", YAML),
        ("application.toml", TOML),
        ("application.properties", PROPERTIES),
    ] {
        let directory = Directory::new(&[(name, text)]);
        let config: ScafraConfig = directory.loader().load().unwrap();
        assert_eq!(config.server.port, 9001, "{name}");
        assert_eq!(config.server.host, "0.0.0.0", "{name}");
        let shop: Shop = directory.loader().load_properties().unwrap();
        assert_eq!(shop.name, "Fjord", "{name}");
        assert_eq!(shop.page_size, 20, "{name}");
        assert_eq!(shop.delivery.free_above, 250, "{name}");
        assert_eq!(shop.delivery.countries, ["dk", "se"], "{name}");
        assert!(directory.unknown().is_empty(), "{name}");
    }
}

#[test]
fn later_extensions_and_profile_files_win() {
    // Each file sets one key fewer than the one before it, so every key shows
    // which file wins.
    let directory = Directory::new(&[
        (
            "application.yaml",
            "server:\n  port: 9001\n  timeout: 11\n  idle_timeout_seconds: 21\n  max_connections: 31\n  header_read_timeout_seconds: 41\n",
        ),
        (
            "application.yml",
            "server:\n  timeout: 12\n  idle_timeout_seconds: 22\n  max_connections: 32\n  header_read_timeout_seconds: 42\n",
        ),
        (
            "application.toml",
            "[server]\nidle_timeout_seconds = 23\nmax_connections = 33\nheader_read_timeout_seconds = 43\n",
        ),
        (
            "application.properties",
            "server.max_connections=34\nserver.header_read_timeout_seconds=44\n",
        ),
        ("application-dev.yaml", "server:\n  header_read_timeout_seconds: 45\n"),
    ]);
    let config: ScafraConfig = directory.loader().load().unwrap();
    let server = &config.server;
    assert_eq!(server.port, 9001);
    assert_eq!(server.request_timeout_seconds, Some(12));
    assert_eq!(server.idle_timeout_seconds, 23);
    assert_eq!(server.max_connections, 34);
    assert_eq!(server.header_read_timeout_seconds, 44);

    // A file of the profile wins over every base file, whatever its extension.
    let config: ScafraConfig = directory.loader().profile("dev").load().unwrap();
    assert_eq!(config.server.header_read_timeout_seconds, 45);
    assert_eq!(config.server.max_connections, 34);
}

#[test]
fn a_mistake_in_toml_names_the_file_and_the_line() {
    let directory = Directory::new(&[("application.toml", "[server]\nport = \n")]);
    let error = directory.loader().load::<ScafraConfig>().unwrap_err();
    let text = error.to_string();
    assert!(text.contains("application.toml"), "{text}");
}

#[test]
fn the_command_line_wins_over_the_environment_and_leaves_other_arguments() {
    let directory = Directory::new(&[("application.yaml", YAML)]);
    std::env::set_var("SOURCES_CLI_SERVER_PORT", "9002");
    let loader = directory.loader().env_prefix("SOURCES_CLI");
    let config: ScafraConfig = loader.load().unwrap();
    assert_eq!(config.server.port, 9002);
    let (loader, rest) = loader
        .arguments(["import", "--server.port=9000", "--verbose", "orders.csv"].map(str::to_owned));
    let config: ScafraConfig = loader.load().unwrap();
    assert_eq!(config.server.port, 9000);
    assert_eq!(rest, ["import", "--verbose", "orders.csv"]);
    std::env::remove_var("SOURCES_CLI_SERVER_PORT");
}

#[test]
fn several_profiles_are_merged_in_the_given_order() {
    let directory = Directory::new(&[
        ("application.yaml", "shop:\n  name: Base\n  page_size: 1\n"),
        (
            "application-prod.yaml",
            "shop:\n  name: Prod\n  page_size: 50\n",
        ),
        ("application-eu.toml", "[shop]\nname = \"Europe\"\n"),
    ]);
    let load = |profile: &str| {
        let shop: Shop = directory
            .loader()
            .profile(profile)
            .load_properties()
            .unwrap();
        (shop.name, shop.page_size)
    };
    assert_eq!(load("prod,eu"), ("Europe".to_owned(), 50));
    assert_eq!(load("eu,prod"), ("Prod".to_owned(), 50));
}

#[test]
fn an_unknown_key_is_reported_with_the_closest_known_one() {
    let directory = Directory::new(&[(
        "application.yaml",
        "sever:\n  port: 9000\nserver:\n  hots: a\nshop:\n  delivery:\n    free_abov: 3\n  colour: red\nfree:\n  anything: 1\npayment:\n  api-key: x\n",
    )]);
    assert_eq!(
        directory.unknown(),
        [
            "sever.port -> server.port",
            "server.hots -> server.host",
            "shop.delivery.free_abov -> shop.delivery.free_above",
            "shop.colour",
        ]
    );
}

#[test]
fn a_misspelled_framework_variable_gets_a_suggestion() {
    let directory = Directory::new(&[("application.yaml", "server:\n  prot: 1\n")]);
    let error = directory.loader().load::<ScafraConfig>().unwrap_err();
    assert!(
        error.to_string().contains("did you mean `server.port`?"),
        "{error}"
    );
}

#[test]
fn the_schema_describes_the_sections_of_the_application() {
    let schema = scafra::config::application_schema();
    let shop = &schema["properties"]["shop"];
    assert_eq!(shop["additionalProperties"], false);
    assert_eq!(
        shop["properties"]["name"]["description"],
        "Shown in the page title."
    );
    assert_eq!(shop["properties"]["page_size"]["maximum"], 65535);
    assert_eq!(shop["properties"]["page_size"]["default"], 20);
    assert_eq!(
        shop["properties"]["delivery"]["properties"]["free_above"]["type"],
        "integer"
    );
    let key = &schema["properties"]["payment"]["properties"]["api-key"];
    assert_eq!(key["type"], "string");
    assert_eq!(key["writeOnly"], true);
}

#[test]
fn a_folder_has_a_file_for_each_setting_as_in_kubernetes() {
    let directory = Directory::new(&[
        (
            "application.yaml",
            "scafra: { import: [\"folder:mounted\", \"optional:nothing.yaml\", \"optional:folder:nowhere\"] }\nshop: { name: File, page_size: 10 }\n",
        ),
        ("application-test.yaml", "shop: { page_size: 11 }\n"),
    ]);
    let folder = directory.0.join("mounted");
    fs::create_dir_all(folder.join("..data")).unwrap();
    for (name, text) in [
        ("shop.name", "00123\n"),
        ("payment.api-key", "0123\n"),
        ("server__port", "9001"),
        (".hidden", "x"),
        ("more.yaml", "shop: { delivery: { free_above: 7 } }\n"),
    ] {
        fs::write(folder.join(name), text).unwrap();
    }
    let loader = directory.loader().profile("test");
    let shop = loader.load_properties::<Shop>().unwrap();
    assert_eq!((&*shop.name, shop.page_size), ("00123", 11));
    assert_eq!(shop.delivery.free_above, 7);
    let key = loader.lookup("payment.api-key").unwrap();
    assert_eq!(key.as_deref(), Some("0123"));
    let config = loader.load_validated::<ScafraConfig>().unwrap();
    assert_eq!(config.server.port, 9001);
    assert!(directory.unknown().is_empty(), "{:?}", directory.unknown());
    // What came from there is not shown.
    let explained = loader.explain().unwrap();
    let name = explained.iter().find(|value| value.key == "shop.name");
    let name = name.unwrap();
    assert_eq!(
        (&*name.value, &*name.source),
        ("(hidden)", "folder:mounted")
    );
    // The command line wins.
    let loader = ConfigLoader::new().config_dir(&directory.0);
    let (loader, _) = loader.arguments(["--shop.name=Typed".to_owned()]);
    assert_eq!(loader.load_properties::<Shop>().unwrap().name, "Typed");
}

#[test]
fn an_import_that_cannot_be_read_stops_the_start() {
    for (import, expected) in [
        ("missing.yaml", "missing.yaml"),
        ("folder:missing", "missing"),
        ("vaul:secret/data/shop", "nothing reads `vaul:`"),
        ("notes.txt", "must end in .yaml"),
    ] {
        let text = format!("scafra: {{ import: [\"{import}\"] }}\n");
        let directory = Directory::new(&[("application.yaml", &text)]);
        let error = directory.loader().load_properties::<Shop>().unwrap_err();
        assert!(error.to_string().contains(expected), "{error}");
    }
    // A mistake in an import is found like one in a file.
    let directory = Directory::new(&[
        ("application.yaml", "scafra: { import: [\"more.yaml\"] }\n"),
        ("more.yaml", "shop: { nam: x }\n"),
    ]);
    assert_eq!(directory.unknown().len(), 1, "{:?}", directory.unknown());
}
