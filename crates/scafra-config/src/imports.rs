//! Settings from other places, named in the list `scafra.import`.
//!
//! ```yaml
//! scafra:
//!   import:
//!     - /etc/shop/region.yaml
//!     - folder:/etc/shop/secrets    # a file for each setting, as in Kubernetes
//!     - optional:local.yaml
//!     - vault:secret/data/shop      # with the library scafra-config-vault
//! ```
//!
//! Later ones win. They win over the files of the application, and the
//! environment and the command line win over them.

use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, OnceLock, PoisonError},
};

use serde_json::Value;

use crate::{
    errors::ConfigError,
    merge::{merge_yaml, parse_leaf_value, set_path, SOURCE_EXTENSIONS},
};

/// Settings from an address, as an object. Nested names and names with dots
/// mean the same.
pub type LoadImport = fn(address: &str) -> Result<Value, Box<dyn std::error::Error + Send + Sync>>;

/// A place that a library can read settings from:
///
/// ```ignore
/// scafra::config::inventory::submit! {
///     ConfigImport { scheme: "vault", load: read_from_vault }
/// }
/// ```
///
/// It is asked once, before there is an application, and has to answer without
/// the runtime of the application. It reads the address of its service and its
/// credentials from the environment. The text of its error must not have a
/// secret in it.
pub struct ConfigImport {
    /// What an address begins with, such as `vault`.
    pub scheme: &'static str,
    /// Reads the values.
    pub load: LoadImport,
}

inventory::collect!(ConfigImport);

const FOLDER: &str = "folder:";
const OPTIONAL: &str = "optional:";

/// `true` for values whose names do not say that they are secret.
pub(crate) fn is_hidden(source: &str) -> bool {
    source.starts_with(FOLDER)
        || inventory::iter::<ConfigImport>().any(|import| {
            source
                .strip_prefix(import.scheme)
                .is_some_and(|rest| rest.starts_with(':'))
        })
}

fn wrong(address: &str, reason: &str) -> ConfigError {
    ConfigError::InvalidValue {
        path: "scafra.import".to_owned(),
        source_kind: format!("`{address}`: {reason}"),
    }
}

/// The list in the files, and then the one in `SCAFRA_CONFIG_IMPORT`.
pub(crate) fn addresses(
    files: &serde_yaml::Value,
    environment: Option<String>,
) -> Result<Vec<String>, ConfigError> {
    let list = files.get("scafra").and_then(|scafra| scafra.get("import"));
    let mut addresses = match list {
        None | Some(serde_yaml::Value::Null) => Vec::new(),
        Some(serde_yaml::Value::String(one)) => vec![one.clone()],
        Some(serde_yaml::Value::Sequence(several)) => several
            .iter()
            .map(|one| one.as_str().map(str::to_owned))
            .collect::<Option<_>>()
            .ok_or_else(|| wrong("", "each import must be a text"))?,
        Some(_) => return Err(wrong("", "it must be a list")),
    };
    let more = environment.unwrap_or_default();
    addresses.extend(
        more.split(',')
            .map(str::trim)
            .filter(|address| !address.is_empty())
            .map(str::to_owned),
    );
    Ok(addresses)
}

/// What an address names: a document for each file or service.
pub(crate) fn read(
    address: &str,
    directory: &Path,
    parse: impl Fn(&Path) -> Result<Option<serde_yaml::Value>, ConfigError>,
) -> Result<Vec<(String, serde_yaml::Value)>, ConfigError> {
    let (address, optional) = match address.strip_prefix(OPTIONAL) {
        Some(address) => (address, true),
        None => (address, false),
    };
    let beside = |path: &str| -> PathBuf { directory.join(path) };
    if let Some(folder) = address.strip_prefix(FOLDER) {
        return match read_folder(&beside(folder), address, parse) {
            Err(ConfigError::Read { source, .. })
                if optional && source.kind() == io::ErrorKind::NotFound =>
            {
                Ok(Vec::new())
            }
            result => result,
        };
    }
    let known = inventory::iter::<ConfigImport>()
        .find(|import| address.starts_with(&format!("{}:", import.scheme)));
    if let Some(import) = known {
        let rest = &address[import.scheme.len() + 1..];
        return match load_once(address, || (import.load)(rest)) {
            Ok(value) => Ok(vec![(address.to_owned(), value)]),
            Err(_) if optional => Ok(Vec::new()),
            Err(reason) => Err(ConfigError::Read {
                path: address.to_owned(),
                source: io::Error::other(reason),
            }),
        };
    }
    let path = address.strip_prefix("file:").unwrap_or(address);
    if let Some((scheme, _)) = path.split_once(':').filter(|(scheme, _)| scheme.len() > 1) {
        return Err(wrong(
            address,
            &format!(
                "nothing reads `{scheme}:`; the libraries scafra-config-vault, -aws, -azure and -google read `vault:`, `aws-secret:`, `aws-parameters:`, `azure-secrets:` and `google-secret:`"
            ),
        ));
    }
    let path = beside(path);
    let is_known = path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| SOURCE_EXTENSIONS.contains(&extension));
    if !is_known {
        return Err(wrong(
            address,
            "the name must end in .yaml, .yml, .toml or .properties",
        ));
    }
    match parse(&path)? {
        Some(document) => Ok(vec![(path.display().to_string(), document)]),
        None if optional => Ok(Vec::new()),
        None => Err(ConfigError::Read {
            path: path.display().to_string(),
            source: io::Error::from(io::ErrorKind::NotFound),
        }),
    }
}

/// `data.url` or `data__url` is a file with that value. A file with the end of
/// a configuration file holds several settings.
fn read_folder(
    folder: &Path,
    address: &str,
    parse: impl Fn(&Path) -> Result<Option<serde_yaml::Value>, ConfigError>,
) -> Result<Vec<(String, serde_yaml::Value)>, ConfigError> {
    let failed = |path: &Path| {
        let path = path.display().to_string();
        move |source| ConfigError::Read { path, source }
    };
    let mut files = Vec::new();
    for entry in fs::read_dir(folder).map_err(failed(folder))? {
        let path = entry.map_err(failed(folder))?.path();
        let name = path.file_name().and_then(|name| name.to_str());
        // Kubernetes keeps the real files in `..data`.
        let Some(name) = name.filter(|name| !name.starts_with('.')) else {
            continue;
        };
        if path.is_file() {
            files.push((name.to_owned(), path));
        }
    }
    files.sort();
    let mut documents = Vec::new();
    let mut single = serde_yaml::Value::Mapping(serde_yaml::Mapping::new());
    for (name, path) in files {
        let is_document = path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| SOURCE_EXTENSIONS.contains(&extension));
        if is_document {
            documents.extend(parse(&path)?.map(|document| (path.display().to_string(), document)));
            continue;
        }
        let text = fs::read_to_string(&path).map_err(failed(&path))?;
        set(
            &mut single,
            &name.replace("__", "."),
            text.trim_end(),
            address,
        )?;
    }
    documents.push((address.to_owned(), single));
    Ok(documents)
}

fn set(
    target: &mut serde_yaml::Value,
    key: &str,
    text: &str,
    address: &str,
) -> Result<(), ConfigError> {
    let value = parse_leaf_value(text);
    set_path(
        target,
        key,
        value,
        address,
        None,
        &mut Default::default(),
        true,
    )
}

/// What the services have answered, by address.
pub(crate) type Known = HashMap<String, Result<serde_yaml::Value, String>>;

fn known() -> MutexGuard<'static, Known> {
    static KNOWN: OnceLock<Mutex<Known>> = OnceLock::new();
    let known = KNOWN.get_or_init(Mutex::default);
    known.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The services are asked again.
pub(crate) fn forget() -> Known {
    std::mem::take(&mut known())
}

pub(crate) fn restore(before: Known) {
    *known() = before;
}

/// Settings are read for each type that wants some, and the service should be
/// asked once.
fn load_once(
    address: &str,
    load: impl FnOnce() -> Result<Value, Box<dyn std::error::Error + Send + Sync>>,
) -> Result<serde_yaml::Value, String> {
    let mut known = known();
    if let Some(result) = known.get(address) {
        return result.clone();
    }
    let result = load()
        .map_err(|error| error.to_string())
        .and_then(|value| nested(value, address).map_err(|error| error.to_string()));
    known.insert(address.to_owned(), result.clone());
    result
}

fn nested(value: Value, address: &str) -> Result<serde_yaml::Value, ConfigError> {
    let Value::Object(settings) = value else {
        return Err(wrong(address, "it must hold an object with settings"));
    };
    let mut target = serde_yaml::Value::Mapping(serde_yaml::Mapping::new());
    for (name, value) in settings {
        let name = name.replace("__", ".");
        match value {
            Value::String(text) => set(&mut target, &name, &text, address)?,
            Value::Object(_) => {
                let below = nested(value, address)?;
                let mut document = serde_yaml::Value::Mapping(serde_yaml::Mapping::new());
                set_path(
                    &mut document,
                    &name,
                    below,
                    address,
                    None,
                    &mut Default::default(),
                    true,
                )?;
                merge_yaml(&mut target, document, "", address, &mut Default::default())?;
            }
            other => {
                let other = serde_yaml::to_value(other).map_err(|_| ConfigError::Serialize)?;
                set_path(
                    &mut target,
                    &name,
                    other,
                    address,
                    None,
                    &mut Default::default(),
                    true,
                )?;
            }
        }
    }
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_can_have_flat_and_nested_names() {
        let value = serde_json::json!({
            "data.url": "postgres://db",
            "data": { "migrate": true },
            "shop__limit": "5"
        });
        let value = nested(value, "vault:x").expect("settings");
        assert_eq!(value["data"]["url"], "postgres://db");
        assert_eq!(value["data"]["migrate"], true);
        assert_eq!(value["shop"]["limit"], 5);
        assert!(nested(Value::from(5), "vault:x").is_err());
    }
}
