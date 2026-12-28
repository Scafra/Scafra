use serde::{de::DeserializeOwned, Serialize};
use std::{
    collections::BTreeMap,
    env, fmt, fs, io,
    marker::PhantomData,
    path::{Path, PathBuf},
};

use crate::{
    errors::{ConfigError, ConfigProblem},
    imports,
    merge::{
        config_path_parts, decode_error, drop_empty_sections, line_of_key, merge_properties,
        merge_yaml, parse_leaf_value, parse_toml, parse_yaml, profile_names, set_path,
        validate_profile, SOURCE_EXTENSIONS,
    },
    schema::{closest, find_unknown, ConfigNamespace, UnknownKey},
};

const SCAFRA_ENV_CONTROLS: [&str; 5] = [
    "PROFILE",
    "CONFIG_DIR",
    "CONFIG_FILE",
    "CONFIG_IMPORT",
    "CONTAINER_RUNTIME",
];
/// Variables for the tools around an application, such as `SCAFRA_DEV_RELOAD`
/// and `SCAFRA_TEST_DATABASE_URL`.
const SCAFRA_ENV_TOOLS: [&str; 2] = ["DEV_", "TEST_"];
/// Deserializes a domain YAML document without reserving framework namespaces.
/// For framework startup use `ConfigLoader::load_validated::<crate::ScafraConfig>()`.
pub fn load_yaml<T: DeserializeOwned>(path: impl AsRef<Path>) -> Result<T, ConfigError> {
    let path = path.as_ref();
    let display_path = path.display().to_string();
    let source = fs::read_to_string(path).map_err(|source| ConfigError::Read {
        path: display_path.clone(),
        source,
    })?;
    let value = parse_yaml(&display_path, &source)?;
    serde_yaml::from_value(value).map_err(|_| ConfigError::Decode {
        location: format!(" from `{display_path}`"),
    })
}

/// A typed configuration value can provide its own validation before startup.
pub trait Config: Sized {
    /// What a broken rule returns.
    type Error: std::error::Error + Send + Sync + 'static;

    /// Selects Scafra namespace/capability checks for framework-owned settings.
    /// Domain configuration retains its own schema, including `security` and
    /// `server` fields. The standard application configuration opts in.
    const FRAMEWORK_CONFIGURATION: bool = false;

    /// Checks rules that are about several values.
    fn validate(&self) -> Result<(), Self::Error>;

    /// Every problem with safe details. Override this when a type can report
    /// more than the first one.
    fn validation_problems(&self) -> Vec<crate::ValidationError> {
        self.validate()
            .err()
            .and_then(|error| Self::validation_details(&error))
            .into_iter()
            .collect()
    }

    /// Returns safe, actionable validation details when the error contains no
    /// configuration values. The default keeps arbitrary validator errors
    /// redacted.
    fn validation_details(_error: &Self::Error) -> Option<crate::ValidationError> {
        None
    }
}

/// Marks a typed properties struct with the configuration path it owns.
pub trait ConfigProperties: Config {
    /// The section, such as `library` or `shop.prices`.
    const CONFIG_PREFIX: &'static str;
}

/// Lazily accessed, typed application properties for a service or component.
#[derive(Debug, Clone)]
pub struct Properties<T> {
    loader: ConfigLoader,
    marker: PhantomData<fn() -> T>,
}

impl<T> Default for Properties<T> {
    fn default() -> Self {
        Self {
            loader: ConfigLoader::default(),
            marker: PhantomData,
        }
    }
}

impl<T> Properties<T> {
    /// Reads the files and the environment of this process.
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads from this loader.
    pub fn with_loader(loader: ConfigLoader) -> Self {
        Self {
            loader,
            marker: PhantomData,
        }
    }

    /// Reads and checks the values.
    pub fn load(&self) -> Result<T, ConfigError>
    where
        T: ConfigProperties + DeserializeOwned + Serialize + Default,
        T::Error: std::fmt::Display,
    {
        self.loader.load_properties()
    }
}

/// Settings that are loaded and checked before the application starts.
///
/// Use it as a field or argument: `settings: Settings<PaymentSettings>`. The
/// graph loads the type once, and startup lists every problem in all settings.
/// It dereferences to `T`.
#[derive(Debug, Default)]
pub struct Settings<T>(std::sync::Arc<T>);

impl<T> Clone for Settings<T> {
    fn clone(&self) -> Self {
        Self(std::sync::Arc::clone(&self.0))
    }
}

impl<T> std::ops::Deref for Settings<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T> Settings<T> {
    /// Wraps a value, normally in a test.
    pub fn new(value: T) -> Self {
        Self(std::sync::Arc::new(value))
    }

    /// Reads and checks the values of this loader.
    pub fn load_from(loader: &ConfigLoader) -> Result<Self, ConfigError>
    where
        T: ConfigProperties + DeserializeOwned + Serialize + Default,
        T::Error: std::fmt::Display,
    {
        loader.section::<T>().map(|(value, _)| Self::new(value))
    }
}

/// Optional capabilities available to one application configuration consumer.
///
/// Cargo features are unified across dependencies. A facade or runner can
/// narrow this mask to its own compiled capabilities even when another direct
/// dependency enables more configuration models. A mask cannot enable code
/// that was not compiled into `scafra-config`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConfigCapabilities {
    /// Whether routes can be closed.
    pub security: bool,
    /// Whether tokens can be checked.
    pub jwt: bool,
    /// Whether keys for tokens can be fetched.
    pub jwks: bool,
    /// Whether `/actuator` can be there.
    pub actuator: bool,
    /// Whether the old scheduler can be there.
    pub scheduler: bool,
    /// Whether the console can be there.
    pub bootui: bool,
    /// Whether the document of the API can be there.
    pub openapi: bool,
    /// Whether a database can be there.
    pub data: bool,
}

// With no features these values happen to be all false, but other feature
// selections require a non-derived implementation.
#[allow(clippy::derivable_impls)]
impl Default for ConfigCapabilities {
    fn default() -> Self {
        Self {
            security: cfg!(feature = "security"),
            jwt: cfg!(feature = "jwt"),
            jwks: cfg!(feature = "jwks"),
            actuator: cfg!(feature = "actuator"),
            scheduler: cfg!(feature = "scheduler"),
            bootui: cfg!(feature = "bootui"),
            openapi: cfg!(feature = "openapi"),
            data: cfg!(feature = "data"),
        }
    }
}

impl ConfigCapabilities {
    pub(crate) fn intersect(self, other: Self) -> Self {
        let security = self.security && other.security;
        let jwt = security && self.jwt && other.jwt;
        Self {
            security,
            jwt,
            jwks: jwt && self.jwks && other.jwks,
            actuator: self.actuator && other.actuator,
            scheduler: self.scheduler && other.scheduler,
            bootui: self.bootui && other.bootui,
            openapi: self.openapi && other.openapi,
            data: self.data && other.data,
        }
    }
}

/// Loader implementing Scafra's configuration precedence chain:
/// defaults, base YAML/YML/TOML/properties files, profile YAML/YML/TOML/properties
/// files, sorted environment values, command line arguments, then explicit
/// overrides. Missing files
/// in a selected directory are optional; explicitly selected directories and
/// files must exist. Every other source failure stops loading.
#[derive(Clone)]
pub struct ConfigLoader {
    source: ConfigSource,
    profile: Option<String>,
    env_prefix: String,
    arguments: BTreeMap<String, String>,
    overrides: BTreeMap<String, String>,
    capabilities: ConfigCapabilities,
    framework_configuration: bool,
}

impl fmt::Debug for ConfigLoader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Domain overrides may contain secrets under arbitrary keys. Neither
        // keys nor values are safe to include in diagnostic output.
        f.debug_struct("ConfigLoader")
            .field("source", &self.source)
            .field("profile", &self.profile)
            .field("env_prefix", &self.env_prefix)
            .field("argument_count", &self.arguments.len())
            .field("override_count", &self.overrides.len())
            .field("capabilities", &self.capabilities)
            .field("framework_configuration", &self.framework_configuration)
            .finish()
    }
}

#[derive(Debug, Clone)]
enum ConfigSource {
    Default,
    ProjectRoot(PathBuf),
    Directory(PathBuf),
    File(PathBuf),
}

#[derive(Debug, Clone)]
enum ResolvedSource {
    Directory(PathBuf),
    File(PathBuf),
}

type MergedConfiguration = (serde_yaml::Value, BTreeMap<String, String>, Option<String>);

impl Default for ConfigLoader {
    fn default() -> Self {
        Self {
            source: ConfigSource::Default,
            profile: None,
            env_prefix: "SCAFRA".to_owned(),
            arguments: BTreeMap::new(),
            overrides: BTreeMap::new(),
            capabilities: ConfigCapabilities::default(),
            framework_configuration: false,
        }
    }
}

impl ConfigLoader {
    /// Reads the files of the working directory and the environment.
    pub fn new() -> Self {
        Self::default()
    }

    /// Enables strict validation of Scafra-owned namespaces in every selected
    /// input before merging. Use this for application configuration; generic
    /// domain settings do not reserve any Scafra field names.
    pub fn framework(mut self) -> Self {
        self.framework_configuration = true;
        self
    }

    /// Narrows the optional capabilities accepted by this loader.
    /// Also selects framework namespace validation.
    ///
    /// This is independent of Cargo feature unification and can never enable
    /// a capability unavailable in the compiled configuration crate. Repeated
    /// calls only narrow the existing mask.
    pub fn capabilities(mut self, capabilities: ConfigCapabilities) -> Self {
        self.framework_configuration = true;
        self.capabilities = self.capabilities.intersect(capabilities);
        self
    }

    /// Selects an application root. For compatibility, `src/resources/` is
    /// used when that directory exists; otherwise the root itself is used.
    /// The selected application root must exist.
    pub fn root(mut self, root: impl Into<PathBuf>) -> Self {
        self.source = ConfigSource::ProjectRoot(root.into());
        self
    }

    /// Selects an exact configuration directory. The directory must exist.
    /// Relative paths are resolved against the process working directory when
    /// configuration is loaded. Conventional files inside it remain optional.
    pub fn config_dir(mut self, directory: impl Into<PathBuf>) -> Self {
        self.source = ConfigSource::Directory(directory.into());
        self
    }

    /// Selects one required YAML, YML, TOML, or properties file as the base source.
    /// Relative paths are resolved against the process working directory when
    /// configuration is loaded. Profile files, when selected, are read from
    /// the same directory as this file.
    pub fn file(mut self, file: impl Into<PathBuf>) -> Self {
        self.source = ConfigSource::File(file.into());
        self
    }

    /// Uses this profile, whatever the environment says.
    pub fn profile(mut self, profile: impl Into<String>) -> Self {
        self.profile = Some(profile.into());
        self
    }

    /// Reads variables that begin with this, and not with `SCAFRA`.
    pub fn env_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.env_prefix = prefix.into();
        self
    }

    /// A value that wins over everything else.
    pub fn override_value(mut self, path: impl Into<String>, value: impl Into<String>) -> Self {
        self.overrides.insert(path.into(), value.into());
        self
    }

    /// Reads `--server.port=9000` from the command line. A dot and `=` make an
    /// argument a setting; every other argument is returned unchanged.
    pub fn arguments(mut self, arguments: impl IntoIterator<Item = String>) -> (Self, Vec<String>) {
        let mut rest = Vec::new();
        for argument in arguments {
            match argument
                .strip_prefix("--")
                .and_then(|setting| setting.split_once('='))
                .filter(|(key, _)| is_setting(key))
            {
                Some((key, value)) => {
                    self.arguments.insert(key.to_owned(), value.to_owned());
                }
                None => rest.push(argument),
            }
        }
        (self, rest)
    }

    /// Returns the active profile from an explicit override or the base
    /// application configuration. Missing profile configuration means
    /// `default`.
    pub fn active_profile(&self) -> Result<String, ConfigError> {
        Ok(self
            .selected_profile()?
            .unwrap_or_else(|| "default".to_owned()))
    }

    /// The profile that was chosen for this run, with [`ConfigLoader::profile`]
    /// or `SCAFRA_PROFILE`, and not by `scafra.profiles.active` in a file.
    #[doc(hidden)]
    pub fn explicit_profile(&self) -> Result<Option<String>, ConfigError> {
        if let Some(profile) = &self.profile {
            return Ok(Some(profile.clone()));
        }
        env::var_os("SCAFRA_PROFILE")
            .map(|profile| {
                profile
                    .into_string()
                    .map_err(|_| ConfigError::InvalidProfile)
            })
            .transpose()
    }

    /// Loads a domain value using its typed schema. Select `.framework()` for
    /// strict framework namespaces, or use validated `crate::ScafraConfig` loading.
    pub fn load<T>(&self) -> Result<T, ConfigError>
    where
        T: DeserializeOwned + Serialize + Default,
    {
        let (merged, origins, _) = self.load_merged::<T>("")?;
        decode_value::<T>(merged, "", &origins)
    }

    /// Loads a typed value and returns the profile used to resolve it.
    pub fn load_with_profile<T>(&self) -> Result<(T, String), ConfigError>
    where
        T: DeserializeOwned + Serialize + Default,
    {
        let (merged, origins, profile) = self.load_merged::<T>("")?;
        let config = decode_value::<T>(merged, "", &origins)?;
        Ok((config, profile.unwrap_or_else(|| "default".to_owned())))
    }

    /// Reads one section of the application, with how it is written.
    pub(crate) fn section<T>(&self) -> Result<(T, serde_yaml::Value), ConfigError>
    where
        T: ConfigProperties + DeserializeOwned + Serialize + Default,
        T::Error: std::fmt::Display,
    {
        let mut loader = self.clone();
        // These are the settings of the application, not of the framework.
        loader.framework_configuration = false;
        loader.load_written()
    }

    /// Does `work` with values that are read from Vault and the like again. When
    /// it fails, the values from before stay.
    #[doc(hidden)]
    pub fn with_fresh_imports<T, E>(work: impl FnOnce() -> Result<T, E>) -> Result<T, E> {
        let before = imports::forget();
        let result = work();
        if result.is_err() {
            imports::restore(before);
        }
        result
    }

    /// Reads one section.
    pub fn load_properties<T>(&self) -> Result<T, ConfigError>
    where
        T: ConfigProperties + DeserializeOwned + Serialize + Default,
        T::Error: std::fmt::Display,
    {
        self.load_written().map(|(value, _)| value)
    }

    fn load_written<T>(&self) -> Result<(T, serde_yaml::Value), ConfigError>
    where
        T: ConfigProperties + DeserializeOwned + Serialize + Default,
        T::Error: std::fmt::Display,
    {
        let mut loader = self.clone();
        loader.framework_configuration |= T::FRAMEWORK_CONFIGURATION;
        let (merged, origins, _) = loader.load_merged::<T>(T::CONFIG_PREFIX)?;
        let value = if T::CONFIG_PREFIX.is_empty() {
            merged
        } else {
            T::CONFIG_PREFIX
                .split('.')
                .try_fold(&merged, |value, segment| match value {
                    serde_yaml::Value::Mapping(map) => {
                        map.get(serde_yaml::Value::String(segment.to_owned()))
                    }
                    _ => None,
                })
                .cloned()
                .unwrap_or_else(|| {
                    serde_yaml::to_value(T::default()).unwrap_or(serde_yaml::Value::Null)
                })
        };
        let config = decode_value::<T>(value.clone(), T::CONFIG_PREFIX, &origins)?;
        check(&config, T::CONFIG_PREFIX, &origins)?;
        Ok((config, value))
    }

    fn load_merged<T>(&self, prefix: &str) -> Result<MergedConfiguration, ConfigError>
    where
        T: Serialize + Default,
    {
        let source = self.resolve_source()?;
        let mut schema = serde_yaml::to_value(T::default()).map_err(|_| ConfigError::Serialize)?;
        // Properties own a subtree; both defaults and environment resolution
        // must use the same fully qualified paths as files and overrides.
        if !prefix.is_empty() {
            for segment in prefix.split('.').rev() {
                let mut parent = serde_yaml::Mapping::new();
                parent.insert(serde_yaml::Value::String(segment.to_owned()), schema);
                schema = serde_yaml::Value::Mapping(parent);
            }
        }
        let mut merged = schema.clone();
        let mut origins = BTreeMap::new();
        let profile = self.merge_files(&mut merged, &mut origins, &source, &schema)?;

        self.merge_environment(&mut merged, &schema, prefix, &mut origins)?;
        for (values, source) in [
            (&self.arguments, "command line"),
            (&self.overrides, "explicit override"),
        ] {
            self.merge_values(&mut merged, prefix, &mut origins, values, source)?;
        }

        if self.framework_configuration {
            validate_resolved_capabilities(&merged, self.capabilities)?;
        }
        Ok((merged, origins, profile))
    }

    /// Merges the base files and those of each selected profile.
    fn merge_files(
        &self,
        merged: &mut serde_yaml::Value,
        origins: &mut BTreeMap<String, String>,
        source: &ResolvedSource,
        schema: &serde_yaml::Value,
    ) -> Result<Option<String>, ConfigError> {
        self.merge_base_sources(merged, origins, source, schema)?;
        let profile = self.profile_from_base(merged)?;
        validate_profile(profile.as_deref())?;

        for profile in profile.iter().flat_map(|names| profile_names(names)) {
            let config_root = source.directory();
            for extension in SOURCE_EXTENSIONS {
                let path = config_root.join(format!("application-{profile}.{extension}"));
                // A selected base file can also match the profile convention.
                // Keep its base-source role while reapplying it in the existing
                // extension order; skipping it would change precedence.
                let allow_profile_selector = source.is_explicit_base_file(&path);
                self.merge_file(merged, origins, path, schema, false, allow_profile_selector)?;
            }
        }
        for (name, mut document) in self.imported(merged, &source.directory())? {
            drop_empty_sections(&mut document, schema);
            merge_yaml(merged, document, "", &name, origins)?;
        }
        Ok(profile)
    }

    /// The documents that `scafra.import` names. They cannot import more.
    fn imported(
        &self,
        merged: &serde_yaml::Value,
        directory: &Path,
    ) -> Result<Vec<(String, serde_yaml::Value)>, ConfigError> {
        let named = env::var("SCAFRA_CONFIG_IMPORT").ok();
        let parse = |path: &Path| {
            let name = path.display().to_string();
            let text = match fs::read_to_string(path) {
                Ok(text) => text,
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(source) => return Err(ConfigError::Read { path: name, source }),
            };
            if path.extension().is_some_and(|kind| kind == "properties") {
                let mut value = serde_yaml::Value::Mapping(serde_yaml::Mapping::new());
                merge_properties(&mut value, &mut BTreeMap::new(), &name, &text, true)?;
                return Ok(Some(value));
            }
            parse_document(path, &text).map(Some)
        };
        let mut documents = Vec::new();
        for address in imports::addresses(merged, named)? {
            documents.extend(imports::read(&address, directory, parse)?);
        }
        for (_, document) in &mut documents {
            if self.framework_configuration {
                validate_profile_selector_source(document, false)?;
                validate_framework_input(document, self.capabilities)?;
                normalize_framework_aliases(document)?;
            }
        }
        Ok(documents)
    }

    fn merge_values(
        &self,
        merged: &mut serde_yaml::Value,
        prefix: &str,
        origins: &mut BTreeMap<String, String>,
        values: &BTreeMap<String, String>,
        source: &str,
    ) -> Result<(), ConfigError> {
        let mut paths = std::collections::BTreeSet::new();
        for (path, value) in values {
            if self.belongs_elsewhere(path, prefix) {
                continue;
            }
            let path = if self.framework_configuration {
                canonical_framework_path(path)
            } else {
                path
            };
            if self.framework_configuration && path == "scafra.profiles.active" {
                return Err(framework_error(path, "profile selection precedes value overrides; use ConfigLoader::profile or SCAFRA_PROFILE"));
            }
            if !paths.insert(path) {
                return Err(framework_error(
                    path,
                    "duplicate canonical property and compatibility alias",
                ));
            }
            let value = parse_leaf_value(value);
            if self.framework_configuration {
                validate_framework_value(path, &value, self.capabilities)?;
            }
            set_path(
                merged,
                path,
                value,
                source,
                None,
                origins,
                self.framework_configuration,
            )?;
        }
        Ok(())
    }

    /// Several types read the same environment. A value for one of them is not
    /// a spelling mistake in another.
    fn belongs_elsewhere(&self, path: &str, namespace: &str) -> bool {
        let is_below = |namespace: &str| {
            let namespace = namespace.replace('.', "_");
            path.replace('.', "_")
                .to_ascii_lowercase()
                .strip_prefix(&namespace.to_ascii_lowercase())
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('_'))
        };
        if self.framework_configuration {
            // The framework's own names always count as the framework's, also
            // when an application type reads the same section.
            inventory::iter::<ConfigNamespace>().any(|application| {
                let root = application.prefix.split('.').next().unwrap_or_default();
                !root.is_empty() && !framework_namespace(root) && is_below(application.prefix)
            })
        } else {
            !namespace.is_empty() && !is_below(namespace)
        }
    }

    /// One value as text, from the files, the environment, the command line and
    /// explicit overrides. `None` when it is not set anywhere.
    pub fn lookup(&self, key: &str) -> Result<Option<String>, ConfigError> {
        Ok(self.lookup_with_source(key)?.map(|(value, _)| value))
    }

    fn lookup_with_source(&self, key: &str) -> Result<Option<(String, String)>, ConfigError> {
        for (values, source) in [
            (&self.overrides, "explicit override"),
            (&self.arguments, "command line"),
        ] {
            if let Some(value) = values.get(key) {
                return Ok(Some((value.clone(), source.to_owned())));
            }
        }
        let prefix = format!("{}_", self.env_prefix.to_ascii_uppercase());
        for separator in ["__", "_"] {
            let name = key.replace('.', separator).replace('-', "_");
            let name = format!("{prefix}{}", name.to_ascii_uppercase());
            if let Ok(value) = env::var(&name) {
                return Ok(Some((value, name)));
            }
        }
        // Mistakes in other sections are reported where they are read.
        let mut lenient = self.clone();
        lenient.framework_configuration = false;
        let source = lenient.resolve_source()?;
        let mut merged = serde_yaml::Value::Mapping(serde_yaml::Mapping::new());
        let mut origins = BTreeMap::new();
        lenient.merge_files(&mut merged, &mut origins, &source, &serde_yaml::Value::Null)?;
        let value = key
            .split('.')
            .try_fold(&merged, |value, part| value.get(part));
        let source = origins.get(key).cloned().unwrap_or_default();
        Ok(value.and_then(scalar).map(|value| (value, source)))
    }

    /// Every setting with its value and its source, for people. Values that
    /// look like secrets are left out.
    pub fn explain(&self) -> Result<Vec<ExplainedValue>, ConfigError> {
        let (merged, origins, _) = self.load_merged::<crate::ScafraConfig>("")?;
        let mut values = BTreeMap::new();
        let framework = serde_yaml::to_value(crate::ScafraConfig::default())
            .map_err(|_| ConfigError::Serialize)?;
        let mut leaves = Vec::new();
        scalar_leaves(&merged, &mut Vec::new(), &mut leaves);
        for (path, value) in leaves {
            let key = path.join(".");
            // The files can hold sections of the application as well.
            if path
                .first()
                .is_some_and(|name| framework.get(name).is_some())
            {
                let source = origins
                    .get(&key)
                    .map_or("default", String::as_str)
                    .to_owned();
                values.insert(key, (value, source));
            }
        }
        for namespace in inventory::iter::<ConfigNamespace>() {
            let defaults = (namespace.defaults)();
            for field in namespace.fields {
                let key = [namespace.prefix, field.name]
                    .into_iter()
                    .filter(|part| !part.is_empty())
                    .collect::<Vec<_>>()
                    .join(".");
                let found = self.lookup_with_source(&key)?.or_else(|| {
                    let default = defaults.as_ref()?.get(field.name)?;
                    Some((
                        scalar(default)
                            .unwrap_or_else(|| serde_json::to_string(default).unwrap_or_default()),
                        "default".to_owned(),
                    ))
                });
                if let Some(found) = found {
                    values.entry(key).or_insert(found);
                }
            }
        }
        Ok(values
            .into_iter()
            .map(|(key, (value, source))| ExplainedValue {
                value: if is_sensitive(&key, &value) || imports::is_hidden(&source) {
                    "(hidden)".to_owned()
                } else {
                    value
                },
                key,
                source,
            })
            .collect())
    }

    /// Every key in the selected files that nothing reads. The application is
    /// only complete when it is linked, so this is for the final program.
    pub fn unknown_keys(&self) -> Result<Vec<UnknownKey>, ConfigError> {
        let source = self.resolve_source()?;
        let mut files = match &source {
            ResolvedSource::Directory(directory) => SOURCE_EXTENSIONS
                .iter()
                .map(|extension| directory.join(format!("application.{extension}")))
                .collect::<Vec<_>>(),
            ResolvedSource::File(file) => vec![file.clone()],
        };
        // A mistake in the framework's sections must not hide the others.
        let mut lenient = self.clone();
        lenient.framework_configuration = false;
        let profiles = lenient.selected_profile()?;
        validate_profile(profiles.as_deref())?;
        for profile in profiles.iter().flat_map(|names| profile_names(names)) {
            for extension in SOURCE_EXTENSIONS {
                let file = source
                    .directory()
                    .join(format!("application-{profile}.{extension}"));
                if !source.is_explicit_base_file(&file) {
                    files.push(file);
                }
            }
        }
        let mut unknown = Vec::new();
        for file in files.iter().filter(|file| file.is_file()) {
            let name = file.display().to_string();
            let text = fs::read_to_string(file).map_err(|source| ConfigError::Read {
                path: name.clone(),
                source,
            })?;
            let value = if file.extension().is_some_and(|kind| kind == "properties") {
                let mut value = serde_yaml::Value::Mapping(serde_yaml::Mapping::new());
                merge_properties(&mut value, &mut BTreeMap::new(), &name, &text, true)?;
                value
            } else {
                parse_document(file, &text)?
            };
            let found = unknown.len();
            find_unknown(&value, &name, self.capabilities, &mut unknown);
            for key in &mut unknown[found..] {
                if let Some(line) = line_of_key_or_section(&name, &text, &key.key) {
                    key.source = format!("{name}:{line}");
                }
            }
        }
        let mut merged = serde_yaml::Value::Mapping(serde_yaml::Mapping::new());
        lenient.merge_files(
            &mut merged,
            &mut BTreeMap::new(),
            &source,
            &serde_yaml::Value::Null,
        )?;
        for (name, document) in lenient.imported(&merged, &source.directory())? {
            find_unknown(&document, &name, self.capabilities, &mut unknown);
        }
        for key in self.arguments.keys() {
            let mut value = serde_yaml::Value::Mapping(serde_yaml::Mapping::new());
            set_path(
                &mut value,
                key,
                serde_yaml::Value::Null,
                "command line",
                None,
                &mut BTreeMap::new(),
                true,
            )?;
            find_unknown(&value, "command line", self.capabilities, &mut unknown);
        }
        Ok(unknown)
    }

    fn selected_profile(&self) -> Result<Option<String>, ConfigError> {
        let mut base = serde_yaml::Value::Mapping(serde_yaml::Mapping::new());
        let mut origins = BTreeMap::new();
        let source = self.resolve_source()?;
        self.merge_base_sources(&mut base, &mut origins, &source, &serde_yaml::Value::Null)?;
        self.profile_from_base(&base)
    }

    fn profile_from_base(&self, base: &serde_yaml::Value) -> Result<Option<String>, ConfigError> {
        if let Some(profile) = self.explicit_profile()? {
            return Ok(Some(profile));
        }

        let active = ["scafra", "profiles", "active"]
            .into_iter()
            .try_fold(base, |value, segment| match value {
                serde_yaml::Value::Mapping(map) => {
                    map.get(serde_yaml::Value::String(segment.to_owned()))
                }
                _ => None,
            })
            .and_then(|active| match active {
                serde_yaml::Value::Sequence(names) => names
                    .iter()
                    .map(serde_yaml::Value::as_str)
                    .collect::<Option<Vec<_>>>()
                    .map(|names| names.join(",")),
                active => active.as_str().map(str::to_owned),
            });
        Ok(active)
    }

    fn resolve_source(&self) -> Result<ResolvedSource, ConfigError> {
        match &self.source {
            ConfigSource::Default => {
                let directory = env::var_os("SCAFRA_CONFIG_DIR");
                let file = env::var_os("SCAFRA_CONFIG_FILE");
                match (directory, file) {
                    (Some(_), Some(_)) => Err(ConfigError::InvalidValue {
                        path: "SCAFRA_CONFIG_DIR/SCAFRA_CONFIG_FILE".to_owned(),
                        source_kind: "both configuration source selectors cannot be set".to_owned(),
                    }),
                    (Some(directory), None) => {
                        let directory = PathBuf::from(directory);
                        validate_source_directory(&directory, "configuration directory")?;
                        Ok(ResolvedSource::Directory(directory))
                    }
                    (None, Some(file)) => {
                        let file = PathBuf::from(file);
                        validate_source_file(&file)?;
                        Ok(ResolvedSource::File(file))
                    }
                    (None, None) => Ok(ResolvedSource::Directory(resolve_project_root(
                        Path::new("."),
                        false,
                    )?)),
                }
            }
            ConfigSource::ProjectRoot(root) => {
                Ok(ResolvedSource::Directory(resolve_project_root(root, true)?))
            }
            ConfigSource::Directory(directory) => {
                validate_source_directory(directory, "configuration directory")?;
                Ok(ResolvedSource::Directory(directory.clone()))
            }
            ConfigSource::File(file) => {
                validate_source_file(file)?;
                Ok(ResolvedSource::File(file.clone()))
            }
        }
    }

    fn merge_base_sources(
        &self,
        target: &mut serde_yaml::Value,
        origins: &mut BTreeMap<String, String>,
        source: &ResolvedSource,
        schema: &serde_yaml::Value,
    ) -> Result<(), ConfigError> {
        match source {
            ResolvedSource::Directory(directory) => {
                for extension in SOURCE_EXTENSIONS {
                    self.merge_file(
                        target,
                        origins,
                        directory.join(format!("application.{extension}")),
                        schema,
                        false,
                        true,
                    )?;
                }
            }
            ResolvedSource::File(file) => {
                self.merge_file(target, origins, file.clone(), schema, true, true)?;
            }
        }
        Ok(())
    }

    /// Returns the effective configuration directory, or the parent directory
    /// when a single file is selected. The default convention uses
    /// `src/resources/` when present and otherwise the process working directory.
    pub fn configuration_root(&self) -> PathBuf {
        match self.resolve_source() {
            Ok(source) => source.directory(),
            Err(_) => match &self.source {
                ConfigSource::Default => PathBuf::from("."),
                ConfigSource::ProjectRoot(root)
                | ConfigSource::Directory(root)
                | ConfigSource::File(root) => root.clone(),
            },
        }
    }

    /// Reads and checks one section.
    pub fn load_validated<T>(&self) -> Result<T, ConfigError>
    where
        T: Config + DeserializeOwned + Serialize + Default,
        T::Error: std::fmt::Display,
    {
        let mut loader = self.clone();
        loader.framework_configuration |= T::FRAMEWORK_CONFIGURATION;
        let (merged, origins, _) = loader.load_merged::<T>("")?;
        let config = decode_value::<T>(merged, "", &origins)?;
        check(&config, "", &origins)?;
        Ok(config)
    }

    /// Loads and validates a typed value and returns the profile used to
    /// resolve it.
    pub fn load_validated_with_profile<T>(&self) -> Result<(T, String), ConfigError>
    where
        T: Config + DeserializeOwned + Serialize + Default,
        T::Error: std::fmt::Display,
    {
        let mut loader = self.clone();
        loader.framework_configuration |= T::FRAMEWORK_CONFIGURATION;
        let (merged, origins, profile) = loader.load_merged::<T>("")?;
        let config = decode_value::<T>(merged, "", &origins)?;
        check(&config, "", &origins)?;
        Ok((config, profile.unwrap_or_else(|| "default".to_owned())))
    }

    fn merge_file(
        &self,
        target: &mut serde_yaml::Value,
        origins: &mut BTreeMap<String, String>,
        path: PathBuf,
        schema: &serde_yaml::Value,
        required: bool,
        allow_profile_selector: bool,
    ) -> Result<(), ConfigError> {
        let display_path = path.display().to_string();
        let source = match fs::read_to_string(&path) {
            Ok(source) => source,
            Err(error) if error.kind() == io::ErrorKind::NotFound && !required => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(missing_source(&path, "configuration file"))
            }
            Err(source) => {
                return Err(ConfigError::Read {
                    path: display_path,
                    source,
                })
            }
        };

        if path.extension().and_then(|extension| extension.to_str()) == Some("properties") {
            let mut input = serde_yaml::Value::Mapping(serde_yaml::Mapping::new());
            merge_properties(
                &mut input,
                &mut BTreeMap::new(),
                &display_path,
                &source,
                self.framework_configuration,
            )?;
            if self.framework_configuration {
                validate_profile_selector_source(&input, allow_profile_selector)?;
                validate_framework_input(&input, self.capabilities)?;
            }
            if self.framework_configuration {
                normalize_framework_aliases(&mut input)?;
                merge_yaml(target, input, "", &display_path, origins)
            } else {
                merge_properties(target, origins, &display_path, &source, false)
            }
        } else {
            let mut value = parse_document(&path, &source)?;
            drop_empty_sections(&mut value, schema);
            if self.framework_configuration {
                validate_profile_selector_source(&value, allow_profile_selector)?;
                validate_framework_input(&value, self.capabilities)?;
                normalize_framework_aliases(&mut value)?;
            }
            merge_yaml(target, value, "", &display_path, origins)
        }
    }

    fn merge_environment(
        &self,
        target: &mut serde_yaml::Value,
        schema: &serde_yaml::Value,
        namespace: &str,
        origins: &mut BTreeMap<String, String>,
    ) -> Result<(), ConfigError> {
        let prefix = format!("{}_", self.env_prefix.to_ascii_uppercase());
        let mut variables = env::vars_os()
            .filter_map(|(key, value)| Some((key.into_string().ok()?, value)))
            .filter(|(key, _)| key.starts_with(&prefix))
            .collect::<Vec<_>>();
        variables.sort_by(|left, right| left.0.cmp(&right.0));
        let ignore_service_links = target
            .get("startup")
            .and_then(|startup| startup.get("ignore_service_link_variables"))
            .and_then(serde_yaml::Value::as_bool)
            .unwrap_or(true);

        for (key, value) in variables {
            let Some(raw_path) = key.strip_prefix(&prefix) else {
                continue;
            };
            let starts_with = |tool: &&str| {
                raw_path
                    .get(..tool.len())
                    .is_some_and(|start| start.eq_ignore_ascii_case(tool))
            };
            if self.env_prefix.eq_ignore_ascii_case("SCAFRA")
                && (SCAFRA_ENV_CONTROLS
                    .iter()
                    .any(|control| raw_path.eq_ignore_ascii_case(control))
                    || SCAFRA_ENV_TOOLS.iter().any(starts_with))
            {
                continue;
            }
            if self.belongs_elsewhere(&raw_path.replace("__", "_"), namespace) {
                continue;
            }
            // Reserved unavailable modules get an actionable diagnostic even
            // though their fields are intentionally absent from the schema.
            let lower = raw_path.to_ascii_lowercase();
            if self.framework_configuration
                && matches!(
                    lower.as_str(),
                    "scafra__profiles__active" | "scafra_profiles_active"
                )
            {
                return Err(framework_error("scafra.profiles.active", "profile selection precedes value overrides; use ConfigLoader::profile or SCAFRA_PROFILE"));
            }

            for namespace in [
                "security",
                "actuator",
                "scheduler",
                "bootui",
                "openapi",
                "data",
            ] {
                if self.framework_configuration
                    && (lower == namespace || lower.starts_with(&format!("{namespace}_")))
                {
                    validate_framework_path(namespace, self.capabilities)?;
                }
            }
            if self.framework_configuration
                && (lower.starts_with("security_jwt_") || lower.starts_with("security__jwt__"))
            {
                validate_framework_path("security.jwt", self.capabilities)?;
            }
            let path = if self.framework_configuration
                && matches!(
                    lower.as_str(),
                    "server_request_timeout_seconds" | "server__request_timeout_seconds"
                ) {
                Ok("server.timeout".to_owned())
            } else {
                // The names of tasks are known, so one that fits two of them
                // is refused and not guessed.
                let guess =
                    !(self.framework_configuration && lower.starts_with("scheduler__tasks__"));
                resolve_environment_path(schema, raw_path, self.framework_configuration).or_else(
                    |()| {
                        guess
                            .then(|| named_by_application(schema, target, raw_path))
                            .flatten()
                            .ok_or(())
                    },
                )
            };
            if path.is_err()
                && (is_declared(schema, raw_path)
                    || (ignore_service_links && is_service_link(raw_path, &value)))
            {
                continue;
            }
            // The whole name, so that the operator finds the variable.
            let path = path.map_err(|()| ConfigError::InvalidValue {
                path: key.clone(),
                source_kind: match double_underscore_spelling(schema, target, raw_path) {
                    Some(spelling) => format!(
                        "{UNKNOWN_ENVIRONMENT_NAME}; did you mean `{}{spelling}`?",
                        &key[..key.len() - raw_path.len()]
                    ),
                    None => UNKNOWN_ENVIRONMENT_NAME.to_owned(),
                },
            })?;
            if origins
                .get(&path)
                .is_some_and(|source| source == "environment")
            {
                return Err(ConfigError::InvalidValue {
                    path,
                    source_kind: "environment".to_owned(),
                });
            }
            if self.framework_configuration {
                validate_framework_path(&path, self.capabilities)?;
            }
            let value = value.into_string().map_err(|_| ConfigError::InvalidValue {
                path: path.clone(),
                source_kind: "environment".to_owned(),
            })?;
            let value = parse_leaf_value(&value);
            if self.framework_configuration {
                validate_framework_value(&path, &value, self.capabilities)?;
            }
            set_path(
                target,
                &path,
                value,
                "environment",
                None,
                origins,
                self.framework_configuration,
            )?;
        }
        Ok(())
    }
}

const UNKNOWN_ENVIRONMENT_NAME: &str =
    "environment variable name; it matches no configuration key, or more than one";

/// Kubernetes gives every container variables for each service in its
/// namespace. For a service called `scafra` they are `SCAFRA_PORT=tcp://…`,
/// `SCAFRA_PORT_8080_TCP_ADDR`, `SCAFRA_SERVICE_HOST`, `SCAFRA_SERVICE_PORT` and
/// the like, and for `scafra-api` the same after `SCAFRA_API_`. They are never
/// settings, so they are not reported as unknown. A name that does match a
/// key is still read. A bare `…_PORT` counts only with a value such as
/// `tcp://10.0.0.7:8080`, so that `SCAFRA_PORT=8080`, meant for
/// `server.port`, is still reported.
fn is_service_link(raw_path: &str, value: &std::ffi::OsStr) -> bool {
    let name = raw_path.to_ascii_uppercase();
    let is_address = value.to_str().is_some_and(|value| {
        ["tcp://", "udp://", "sctp://"]
            .iter()
            .any(|scheme| value.starts_with(scheme))
    });
    // The name of the service comes first, and can have `_` in it.
    std::iter::once(name.as_str())
        .chain(name.match_indices('_').map(|(index, _)| &name[index + 1..]))
        .any(|link| is_link_variable(link, is_address))
}

fn is_link_variable(name: &str, is_address: bool) -> bool {
    if (name == "PORT" && is_address)
        || matches!(name, "SERVICE_HOST" | "SERVICE_PORT")
        || name.starts_with("SERVICE_PORT_")
    {
        return true;
    }
    // PORT_<number>_<protocol>, optionally with _PROTO, _PORT or _ADDR.
    let Some(rest) = name.strip_prefix("PORT_") else {
        return false;
    };
    let mut parts = rest.split('_');
    let number = parts.next().unwrap_or_default();
    let protocol = parts.next().unwrap_or_default();
    let field = parts.next();
    !number.is_empty()
        && number.bytes().all(|byte| byte.is_ascii_digit())
        && matches!(protocol, "TCP" | "UDP" | "SCTP")
        && matches!(field, None | Some("PROTO" | "PORT" | "ADDR"))
        && parts.next().is_none()
}

/// Parses a file by its extension, except `.properties`.
fn parse_document(path: &Path, source: &str) -> Result<serde_yaml::Value, ConfigError> {
    let name = path.display().to_string();
    if path
        .extension()
        .is_some_and(|extension| extension == "toml")
    {
        parse_toml(&name, source)
    } else {
        parse_yaml(&name, source)
    }
}

fn is_setting(key: &str) -> bool {
    key.contains('.')
        && key.split('.').all(|part| {
            !part.is_empty()
                && part
                    .chars()
                    .all(|character| character.is_ascii_alphanumeric() || "_-".contains(character))
        })
}

impl ResolvedSource {
    fn is_explicit_base_file(&self, candidate: &Path) -> bool {
        let Self::File(selected) = self else {
            return false;
        };
        selected == candidate
            || fs::canonicalize(selected)
                .ok()
                .zip(fs::canonicalize(candidate).ok())
                .is_some_and(|(selected, candidate)| selected == candidate)
    }

    fn directory(&self) -> PathBuf {
        match self {
            Self::Directory(directory) => directory.clone(),
            Self::File(file) => file
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."))
                .to_owned(),
        }
    }
}

fn resolve_project_root(root: &Path, required: bool) -> Result<PathBuf, ConfigError> {
    if required {
        validate_source_directory(root, "application root")?;
    }

    let resources = root.join("src").join("resources");
    match fs::metadata(&resources) {
        Ok(metadata) if metadata.is_dir() => Ok(resources),
        Ok(_) => Ok(root.to_owned()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(root.to_owned()),
        Err(source) => Err(ConfigError::Read {
            path: resources.display().to_string(),
            source,
        }),
    }
}

fn validate_source_directory(path: &Path, source_kind: &'static str) -> Result<(), ConfigError> {
    match fs::metadata(path) {
        Ok(metadata) if metadata.is_dir() => Ok(()),
        Ok(_) => Err(invalid_source_path(path, source_kind, "a directory")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            Err(missing_source(path, source_kind))
        }
        Err(source) => Err(ConfigError::Read {
            path: path.display().to_string(),
            source,
        }),
    }
}

fn validate_source_file(path: &Path) -> Result<(), ConfigError> {
    if !matches!(
        path.extension().and_then(|extension| extension.to_str()),
        Some("yaml" | "yml" | "toml" | "properties")
    ) {
        return Err(invalid_source_path(
            path,
            "configuration file",
            "a `.yaml`, `.yml`, `.toml`, or `.properties` file",
        ));
    }

    match fs::metadata(path) {
        Ok(metadata) if metadata.is_file() => Ok(()),
        Ok(_) => Err(invalid_source_path(
            path,
            "configuration file",
            "a regular file",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            Err(missing_source(path, "configuration file"))
        }
        Err(source) => Err(ConfigError::Read {
            path: path.display().to_string(),
            source,
        }),
    }
}

fn missing_source(path: &Path, source_kind: &str) -> ConfigError {
    ConfigError::Read {
        path: path.display().to_string(),
        source: io::Error::new(
            io::ErrorKind::NotFound,
            format!("required {source_kind} does not exist"),
        ),
    }
}

fn invalid_source_path(path: &Path, source_kind: &str, expected: &str) -> ConfigError {
    ConfigError::InvalidValue {
        path: path.display().to_string(),
        source_kind: format!("invalid {source_kind} path; expected {expected}"),
    }
}

/// Resolves an environment suffix to a serialized configuration path.
///
/// Double underscores are the explicit path separator. Single-underscore
/// names retain the historical spelling when the serialized schema identifies
/// exactly one path.
fn resolve_environment_path(
    target: &serde_yaml::Value,
    raw_path: &str,
    framework_configuration: bool,
) -> Result<String, ()> {
    if raw_path.is_empty() || !valid_environment_name(raw_path) {
        return Err(());
    }

    if raw_path.contains("__") {
        let explicit = raw_path.split("__").collect::<Vec<_>>();
        if framework_configuration
            && explicit.len() == 4
            && explicit[0].eq_ignore_ascii_case("scheduler")
            && explicit[1].eq_ignore_ascii_case("tasks")
        {
            let name = resolve_task_environment_name(explicit[2])?;
            let parts = vec![
                "scheduler".to_owned(),
                "tasks".to_owned(),
                name,
                explicit[3].to_ascii_lowercase(),
            ];
            if !path_exists(target, &parts, "") {
                return Err(());
            }
            return Ok(parts.join("."));
        }
        let parts = raw_path
            .split("__")
            .map(str::to_ascii_lowercase)
            .collect::<Vec<_>>();
        // The application chooses the name of a further database, and the
        // field is checked together with those from other sources.
        if framework_configuration
            && matches!(parts.as_slice(), [data, databases, name, field]
                if data == "data" && databases == "databases" && !name.is_empty() && !field.is_empty())
        {
            return Ok(parts.join("."));
        }
        if parts.iter().any(String::is_empty) || !path_exists(target, &parts, "") {
            return Err(());
        }
        return Ok(parts.join("."));
    }

    let tokens = raw_path.split('_').collect::<Vec<_>>();
    if tokens.iter().any(|token| token.is_empty()) {
        return Err(());
    }
    let mut candidates = std::collections::BTreeSet::new();
    legacy_path_candidates(
        target,
        &tokens,
        0,
        "",
        &mut Vec::new(),
        &mut candidates,
        framework_configuration,
    );
    if candidates.len() != 1 {
        return Err(());
    }
    candidates.into_iter().next().ok_or(())
}

// Dynamic registration names are case-sensitive. Ordinary environment spelling
// is case-insensitive only when it identifies one linked registration. The
// explicit hex spelling also represents dots, double underscores and collisions.
fn resolve_task_environment_name(name: &str) -> Result<String, ()> {
    const HEX_PREFIX: &str = "TASK_HEX_";
    if name
        .get(..HEX_PREFIX.len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(HEX_PREFIX))
    {
        let hex = &name[HEX_PREFIX.len()..];
        if hex.is_empty()
            || !hex.len().is_multiple_of(2)
            || hex.len() > 128
            || !hex.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(());
        }
        let bytes = (0..hex.len())
            .step_by(2)
            .map(|offset| u8::from_str_radix(&hex[offset..offset + 2], 16).map_err(|_| ()))
            .collect::<Result<Vec<_>, _>>()?;
        let decoded = String::from_utf8(bytes).map_err(|_| ())?;
        if decoded.is_empty()
            || !decoded
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
        {
            return Err(());
        }
        return Ok(decoded);
    }
    canonical_task_environment_name(name)
}

fn canonical_task_environment_name(name: &str) -> Result<String, ()> {
    #[cfg(feature = "scheduler")]
    {
        let mut matches = inventory::iter::<scafra_scheduler::ScheduledTaskRegistration>()
            .filter(|registration| registration.name.eq_ignore_ascii_case(name));
        if let Some(registration) = matches.next() {
            if matches.next().is_some() {
                return Err(());
            }
            return Ok(registration.name.to_owned());
        }
    }
    Ok(name.to_ascii_lowercase())
}

fn valid_environment_name(name: &str) -> bool {
    name.chars()
        .all(|character| character.is_ascii_alphanumeric() || matches!(character, '_' | '-'))
}

/// The path of a value below a map, such as `clients.stock.url` from
/// `CLIENTS__STOCK__URL`. The application chooses the names in a map, so the
/// schema has none of them. A name that the files have is found without regard
/// to case, with `_` for `-`. The type of the section checks the rest.
fn named_by_application(
    schema: &serde_yaml::Value,
    known: &serde_yaml::Value,
    raw_path: &str,
) -> Option<String> {
    let mut schema = Some(schema);
    let mut known = Some(known);
    let mut path = Vec::new();
    for part in raw_path.to_ascii_lowercase().split("__") {
        if part.is_empty() || !valid_environment_name(part) {
            return None;
        }
        if let Some(value) = schema {
            let fields = value.as_mapping()?;
            if fields.is_empty() {
                schema = None;
            } else {
                schema = Some(fields.get(part)?);
            }
        }
        let same = |name: &str| name.to_ascii_lowercase().replace('-', "_") == part;
        let found = known
            .and_then(serde_yaml::Value::as_mapping)
            .into_iter()
            .flatten()
            .filter_map(|(name, value)| Some((name.as_str()?, value)))
            .find(|(name, _)| same(name));
        known = found.map(|(_, value)| value);
        path.push(found.map_or(part, |(name, _)| name).to_owned());
    }
    schema.is_none().then(|| path.join("."))
}

/// `CLIENTS__LAGER__URL` for `CLIENTS_LAGER_URL`, when a file has an entry
/// `clients.lager`. The name of an entry is chosen by the application, so a
/// single `_` cannot say where it ends; `__` can. Each part is the longest
/// run of words that names a key in the files, and the words after the last
/// such key are one field. Only a spelling that the loader reads is offered.
fn double_underscore_spelling(
    schema: &serde_yaml::Value,
    known: &serde_yaml::Value,
    raw_path: &str,
) -> Option<String> {
    if raw_path.contains("__") {
        return None;
    }
    let words = raw_path.split('_').collect::<Vec<_>>();
    if words.iter().any(|word| word.is_empty()) {
        return None;
    }
    let mut parts = Vec::new();
    let mut node = known;
    // Below the entry, the schema of the application is not known.
    let mut fixed = Some(schema);
    let mut names_entry = false;
    let mut rest = words.as_slice();
    while let Some(mapping) = node.as_mapping().filter(|_| !rest.is_empty()) {
        let found = (1..=rest.len()).rev().find_map(|count| {
            let name = rest[..count].join("_").to_ascii_lowercase();
            mapping.iter().find_map(|(key, value)| {
                let key = key.as_str()?.to_ascii_lowercase().replace('-', "_");
                (key == name).then_some((count, value))
            })
        });
        let Some((count, value)) = found else {
            break;
        };
        let part = rest[..count].join("_").to_ascii_lowercase();
        fixed = fixed.and_then(|schema| schema.get(part.as_str()));
        names_entry |= fixed.is_none();
        parts.push(rest[..count].join("_"));
        node = value;
        rest = &rest[count..];
    }
    if !rest.is_empty() {
        parts.push(rest.join("_"));
    }
    if !names_entry {
        return None;
    }
    let spelling = parts.join("__");
    named_by_application(schema, known, &spelling).map(|_| spelling)
}

fn path_exists(value: &serde_yaml::Value, parts: &[String], parent_path: &str) -> bool {
    let Some((part, remaining)) = parts.split_first() else {
        return !parent_path.is_empty();
    };
    let Some(mapping) = value.as_mapping() else {
        return false;
    };
    let key = serde_yaml::Value::String(part.clone());
    let child_path = append_config_path(parent_path, part);

    if let Some(child) = mapping.get(&key) {
        return remaining.is_empty()
            || path_exists(child, remaining, &child_path)
            || (parent_path == "scheduler.tasks"
                && scheduled_task_schema()
                    .is_some_and(|schema| path_exists(&schema, remaining, &child_path)));
    }
    if is_omitted_secret_field(parent_path, part) {
        return remaining.is_empty();
    }
    if parent_path == "scheduler.tasks" && !remaining.is_empty() {
        return scheduled_task_schema()
            .is_some_and(|schema| path_exists(&schema, remaining, &child_path));
    }
    parent_path != "scheduler.tasks" && mapping.is_empty() && remaining.is_empty()
}

fn legacy_path_candidates(
    value: &serde_yaml::Value,
    tokens: &[&str],
    offset: usize,
    parent_path: &str,
    current_path: &mut Vec<String>,
    candidates: &mut std::collections::BTreeSet<String>,
    framework_configuration: bool,
) {
    if offset == tokens.len() {
        if !current_path.is_empty() {
            candidates.insert(current_path.join("."));
        }
        return;
    }
    let Some(mapping) = value.as_mapping() else {
        return;
    };

    for (key, child) in mapping {
        let Some(key) = key.as_str() else {
            continue;
        };
        let key_tokens = key.split('_').collect::<Vec<_>>();
        let end = offset + key_tokens.len();
        if end > tokens.len()
            || !key_tokens
                .iter()
                .zip(&tokens[offset..end])
                .all(|(left, right)| left.eq_ignore_ascii_case(right))
        {
            continue;
        }
        current_path.push(key.to_owned());
        let child_path = append_config_path(parent_path, key);
        legacy_path_candidates(
            child,
            tokens,
            end,
            &child_path,
            current_path,
            candidates,
            framework_configuration,
        );
        current_path.pop();
    }

    for secret_field in omitted_secret_fields(parent_path) {
        let key_tokens = secret_field.split('_').collect::<Vec<_>>();
        let end = offset + key_tokens.len();
        if end == tokens.len()
            && key_tokens
                .iter()
                .zip(&tokens[offset..end])
                .all(|(left, right)| left.eq_ignore_ascii_case(right))
        {
            current_path.push((*secret_field).to_owned());
            candidates.insert(current_path.join("."));
            current_path.pop();
        }
    }

    if parent_path == "scheduler.tasks" {
        let Some(task_schema) = scheduled_task_schema() else {
            return;
        };
        for end in (offset + 1)..tokens.len() {
            let requested = tokens[offset..end].join("_");
            let task_name = if framework_configuration {
                let Ok(name) = canonical_task_environment_name(&requested) else {
                    continue;
                };
                name
            } else {
                requested.to_ascii_lowercase()
            };
            current_path.push(task_name.clone());
            legacy_path_candidates(
                &task_schema,
                tokens,
                end,
                &append_config_path(parent_path, &task_name),
                current_path,
                candidates,
                framework_configuration,
            );
            current_path.pop();
        }
    } else if parent_path != "scheduler.tasks" && mapping.is_empty() && offset + 1 == tokens.len() {
        let key = tokens[offset].to_ascii_lowercase();
        current_path.push(key);
        candidates.insert(current_path.join("."));
        current_path.pop();
    }
}

pub(crate) fn omitted_secret_fields(parent_path: &str) -> &'static [&'static str] {
    // These serde-skipped keys are intentionally absent from the serialized
    // default, but remain valid deserialization targets for secret injection.
    match parent_path {
        #[cfg(feature = "security")]
        "security.jwt" => &["secret"],
        #[cfg(feature = "security")]
        "security.basic" => &["password"],
        #[cfg(feature = "actuator")]
        "actuator.security" => &["bearer_token"],
        _ => &[],
    }
}

fn is_omitted_secret_field(parent_path: &str, field: &str) -> bool {
    omitted_secret_fields(parent_path).contains(&field)
}

fn scheduled_task_schema() -> Option<serde_yaml::Value> {
    #[cfg(feature = "scheduler")]
    {
        serde_yaml::to_value(scafra_scheduler::ScheduledTaskConfig::default()).ok()
    }
    #[cfg(not(feature = "scheduler"))]
    {
        None
    }
}

fn append_config_path(parent_path: &str, segment: &str) -> String {
    if parent_path.is_empty() {
        segment.to_owned()
    } else {
        format!("{parent_path}.{segment}")
    }
}

/// Validates a decoded value. A problem with a key that a file sets names the
/// file and the line, such as `application.yaml:4`, as a value of the wrong
/// type does. Other sources keep the form `server.port: must ...`.
fn check<T: Config>(
    config: &T,
    prefix: &str,
    origins: &BTreeMap<String, String>,
) -> Result<(), ConfigError> {
    let Err(error) = config.validate() else {
        return Ok(());
    };
    let mut problems = config.validation_problems();
    if problems.is_empty() {
        problems.extend(T::validation_details(&error));
    }
    Err(ConfigError::Validation(
        problems
            .iter()
            .map(|problem| {
                // A section names its fields with or without its prefix.
                let key = if prefix.is_empty() || problem.field.starts_with(&format!("{prefix}.")) {
                    problem.field.to_owned()
                } else {
                    format!("{prefix}.{}", problem.field)
                };
                match origin_of(origins, &key).and_then(|source| file_with_line(source, &key)) {
                    Some(file) => format!("`{}` from `{file}`: {}", problem.field, problem.message),
                    None => format!("{}: {}", problem.field, problem.message),
                }
            })
            .collect::<Vec<_>>()
            .join("\n"),
    ))
}

/// The source of `key`, or of the nearest section above it that one source set.
fn origin_of<'a>(origins: &'a BTreeMap<String, String>, key: &str) -> Option<&'a str> {
    origins
        .iter()
        .filter(|(origin, _)| {
            key.strip_prefix(origin.as_str())
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
        })
        .max_by_key(|(origin, _)| origin.len())
        .map(|(_, source)| source.as_str())
}

/// Decodes a value and reports every key that has a problem.
///
/// Serde stops at the first problem. The bad value is therefore replaced with
/// its default and decoding is repeated until nothing new is found.
fn decode_value<T>(
    mut value: serde_yaml::Value,
    prefix: &str,
    origins: &BTreeMap<String, String>,
) -> Result<T, ConfigError>
where
    T: DeserializeOwned + Serialize + Default,
{
    const LIMIT: usize = 100;
    let defaults = serde_yaml::to_value(T::default()).map_err(|_| ConfigError::Serialize)?;
    let mut problems = Vec::<ConfigProblem>::new();
    while problems.len() < LIMIT {
        let error = match serde_path_to_error::deserialize::<_, T>(value.clone()) {
            Ok(decoded) if problems.is_empty() => return Ok(decoded),
            Ok(_) => break,
            Err(error) => error,
        };
        let segments = error
            .path()
            .iter()
            .filter_map(|segment| match segment {
                serde_path_to_error::Segment::Map { key } => Some(key.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        if segments.is_empty() {
            if problems.is_empty() {
                return Err(decode_error(error.into_inner(), origins));
            }
            break;
        }
        let path = segments.join(".");
        let key = if prefix.is_empty() {
            path
        } else {
            format!("{prefix}.{path}")
        };
        if problems.iter().any(|problem| problem.key == key) {
            break;
        }
        // The text before "expected" can contain the configured value.
        let rendered = error.inner().to_string();
        let expected = rendered
            .rsplit_once("expected ")
            .map(|(_, expected)| expected.split(" at line ").next().unwrap_or(expected))
            .filter(|expected| !expected.is_empty())
            .unwrap_or("a valid value")
            .to_owned();
        let source = origin_of(origins, &key).map(|source| with_line(source, &key));
        problems.push(ConfigProblem {
            key,
            source,
            expected,
        });
        let default = segments
            .iter()
            .try_fold(&defaults, |node, segment| node.get(segment))
            .cloned()
            .unwrap_or(serde_yaml::Value::Null);
        let Some(target) = segments
            .iter()
            .try_fold(&mut value, |node, segment| node.get_mut(segment))
        else {
            break;
        };
        *target = default;
    }
    Err(ConfigError::Problems(problems))
}

/// `application.yaml:4` when the key is found on that line of the file, so an
/// editor can open it there. Other sources, such as `environment`, stay as
/// they are.
fn with_line(source: &str, key: &str) -> String {
    file_with_line(source, key).unwrap_or_else(|| source.to_owned())
}

/// `application.yaml:4`, or `application.yaml` when the line is not found.
/// `None` when `source` is not a configuration file.
fn file_with_line(source: &str, key: &str) -> Option<String> {
    let path = Path::new(source);
    let is_file = path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| SOURCE_EXTENSIONS.contains(&extension))
        && path.is_file();
    if !is_file {
        return None;
    }
    Some(
        fs::read_to_string(path)
            .ok()
            .and_then(|text| line_of_key_or_section(source, &text, key))
            .map_or_else(|| source.to_owned(), |line| format!("{source}:{line}")),
    )
}

/// The line of `key`, or of the nearest section above it: a key in a flow
/// mapping, such as `desk: { people: 50 }`, has the line of its section.
fn line_of_key_or_section(path: &str, text: &str, key: &str) -> Option<usize> {
    std::iter::successors(Some(key), |key| {
        key.rsplit_once('.').map(|(section, _)| section)
    })
    .find_map(|key| line_of_key(path, text, key))
}

// Profile selection is complete before profile-specific files are merged.
// Only base inputs may carry the loader-owned selector; a late selector would
// deserialize successfully but could not affect which files were selected.
fn validate_profile_selector_source(
    input: &serde_yaml::Value,
    allow: bool,
) -> Result<(), ConfigError> {
    if !allow
        && input
            .get("scafra")
            .and_then(|value| value.get("profiles"))
            .is_some_and(|value| value.get("active").is_some())
    {
        return Err(framework_error("scafra.profiles.active", "profile-specific files cannot select a profile; use a base application file, ConfigLoader::profile or SCAFRA_PROFILE"));
    }
    Ok(())
}

/// Framework-owned namespaces are reserved when framework validation is selected.
/// Validate each selected input before merging so an
/// override cannot erase an unavailable security policy.
fn validate_framework_input(
    input: &serde_yaml::Value,
    capabilities: ConfigCapabilities,
) -> Result<(), ConfigError> {
    let Some(mapping) = input.as_mapping() else {
        return Ok(());
    };
    for (key, value) in mapping {
        let Some(key) = key.as_str() else { continue };
        if framework_namespace(key) {
            validate_framework_value(key, value, capabilities)?;
        }
    }
    Ok(())
}

pub(crate) fn framework_namespace(key: &str) -> bool {
    matches!(
        key,
        "server"
            | "shutdown"
            | "logging"
            | "startup"
            | "security"
            | "actuator"
            | "scheduler"
            | "bootui"
            | "openapi"
            | "data"
            | "scafra"
    )
}

fn validate_framework_value(
    path: &str,
    value: &serde_yaml::Value,
    capabilities: ConfigCapabilities,
) -> Result<(), ConfigError> {
    validate_framework_path(path, capabilities)?;
    if path == "scheduler.tasks" {
        if let Some(tasks) = value.as_mapping() {
            for (name, task) in tasks {
                let Some(name) = name.as_str() else {
                    return Err(framework_error(path, "task names must be strings"));
                };
                let Some(fields) = task.as_mapping() else {
                    return Err(framework_error(
                        path,
                        "each task must be an object with enabled or interval_ms fields",
                    ));
                };
                for (field, value) in fields {
                    let Some(field) = field
                        .as_str()
                        .filter(|field| matches!(*field, "enabled" | "interval_ms"))
                    else {
                        return Err(framework_error(path, "unknown scheduled task field"));
                    };
                    validate_framework_value(
                        &format!("{path}.{name}.{field}"),
                        value,
                        capabilities,
                    )?;
                }
            }
            return Ok(());
        }
    }
    if value.is_sequence() && framework_namespace(path.split('.').next().unwrap_or_default()) {
        // Serde can deserialize some structs from positional sequences. Permit
        // arrays only at schema-declared list leaves, so a parent sequence
        // cannot conceal capability-gated fields from the namespace checks.
        let schema = serde_yaml::to_value(crate::ScafraConfig::default())
            .map_err(|_| ConfigError::Serialize)?;
        let expected = canonical_framework_path(path)
            .split('.')
            .try_fold(&schema, |node, key| node.get(key));
        // This list is for the loader, and no part of `ScafraConfig`.
        let is_import = path == "scafra.import";
        if !is_import && !expected.is_some_and(serde_yaml::Value::is_sequence) {
            return Err(framework_error(
                path,
                "a sequence is not supported for this framework property",
            ));
        }
    }
    if let Some(mapping) = value.as_mapping() {
        for (key, child) in mapping {
            let Some(key) = key.as_str() else {
                return Err(framework_error(
                    path,
                    "framework configuration keys must be strings",
                ));
            };
            validate_framework_value(&format!("{path}.{key}"), child, capabilities)?;
        }
    }
    Ok(())
}

fn framework_error(path: &str, reason: &str) -> ConfigError {
    ConfigError::InvalidValue {
        path: path.to_owned(),
        source_kind: reason.to_owned(),
    }
}

fn validate_framework_path(
    path: &str,
    capabilities: ConfigCapabilities,
) -> Result<(), ConfigError> {
    let namespace = path.split('.').next().unwrap_or_default();
    if !framework_namespace(namespace) {
        return Ok(());
    }
    let available = (namespace != "security" || capabilities.security)
        && (namespace != "actuator" || capabilities.actuator)
        && (namespace != "scheduler" || capabilities.scheduler)
        && (namespace != "bootui" || capabilities.bootui)
        && (namespace != "openapi" || capabilities.openapi)
        && (namespace != "data" || capabilities.data);
    if !available {
        return Err(framework_error(
            namespace,
            "module is unavailable; enable its Cargo feature or remove its configuration",
        ));
    }
    if (path == "security.jwt" || path.starts_with("security.jwt.")) && !capabilities.jwt {
        return Err(framework_error(
            "security.jwt",
            "JWT is unavailable; enable the jwt Cargo feature",
        ));
    }
    if matches!(
        path,
        "security.jwt.jwk_set_uri"
            | "security.jwt.cache_ttl_seconds"
            | "security.jwt.refresh_cooldown_seconds"
            | "security.jwt.connect_timeout_ms"
            | "security.jwt.request_timeout_ms"
    ) && !capabilities.jwks
    {
        return Err(framework_error(
            "security.jwt",
            "remote JWT keys are unavailable; enable the jwks Cargo feature",
        ));
    }
    let mut schema =
        serde_yaml::to_value(crate::ScafraConfig::default()).map_err(|_| ConfigError::Serialize)?;
    // The profile selector is loader-owned, rather than part of crate::ScafraConfig.
    if let Some(mapping) = schema.as_mapping_mut() {
        mapping.insert(
            "scafra".into(),
            serde_yaml::from_str("{profiles: {active: null}, import: []}")
                .map_err(|_| ConfigError::Serialize)?,
        );
    }
    let parts = config_path_parts(canonical_framework_path(path), true)
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let dynamic_task_entry = cfg!(feature = "scheduler")
        && parts.len() == 3
        && parts[0] == "scheduler"
        && parts[1] == "tasks";
    // `data.databases.<name>` has a name that the application chooses, and the
    // same fields as `data` itself.
    #[cfg(feature = "data")]
    if let [data, databases, _, field @ ..] = parts.as_slice() {
        if data == "data" && databases == "databases" {
            let known = serde_yaml::to_value(crate::DatabaseConfig::default())
                .map_err(|_| ConfigError::Serialize)?;
            return match field {
                [] => Ok(()),
                [field] if known.get(field.as_str()).is_some() => Ok(()),
                _ => Err(framework_error(
                    path,
                    "unknown framework configuration field; a database has `url` and the limits of `data`",
                )),
            };
        }
    }
    if dynamic_task_entry || path_exists(&schema, &parts, "") {
        Ok(())
    } else {
        let (parent, name) = parts.split_at(parts.len() - 1);
        let suggestion = parent
            .iter()
            .try_fold(&schema, |node, part| node.get(part.as_str()))
            .and_then(serde_yaml::Value::as_mapping)
            .and_then(|siblings| {
                closest(
                    &name[0],
                    siblings.keys().filter_map(serde_yaml::Value::as_str),
                )
            })
            .map(|name| {
                let path = parent
                    .iter()
                    .map(String::as_str)
                    .chain([name])
                    .collect::<Vec<_>>();
                format!("; did you mean `{}`?", path.join("."))
            });
        Err(framework_error(
            path,
            &format!(
                "unknown framework configuration field{}",
                suggestion.unwrap_or_default()
            ),
        ))
    }
}

// An issuer can be a claim restriction on a locally verified token. Only the
// resolved combination of issuer plus absence of a local secret implies remote
// discovery, so this check runs after all precedence layers have been applied.
fn validate_resolved_capabilities(
    value: &serde_yaml::Value,
    capabilities: ConfigCapabilities,
) -> Result<(), ConfigError> {
    let Some(jwt) = value
        .get("security")
        .and_then(|security| security.get("jwt"))
    else {
        return Ok(());
    };
    let has_issuer = jwt
        .get("issuer_uri")
        .is_some_and(|issuer| !issuer.is_null());
    let has_secret = jwt.get("secret").is_some_and(|secret| !secret.is_null());
    if !capabilities.jwks && has_issuer && !has_secret {
        return Err(framework_error("security.jwt", "issuer discovery is unavailable; enable the jwks Cargo feature or configure a local secret"));
    }
    Ok(())
}

// Normalize before precedence merging. Serde aliases alone would leave both
// spellings beside the serialized default and fail with a duplicate field.
fn canonical_framework_path(path: &str) -> &str {
    match path {
        "server.request_timeout_seconds" => "server.timeout",
        _ => path,
    }
}

fn normalize_framework_aliases(value: &mut serde_yaml::Value) -> Result<(), ConfigError> {
    let Some(server) = value
        .get_mut("server")
        .and_then(serde_yaml::Value::as_mapping_mut)
    else {
        return Ok(());
    };
    let alias = serde_yaml::Value::String("request_timeout_seconds".to_owned());
    let canonical = serde_yaml::Value::String("timeout".to_owned());
    if let Some(value) = server.remove(&alias) {
        if server.contains_key(&canonical) {
            return Err(framework_error(
                "server.timeout",
                "duplicate canonical property and compatibility alias",
            ));
        }
        server.insert(canonical, value);
    }
    Ok(())
}

/// Whether a component declares exactly this key, such as `mail.enabled` in
/// `when = "mail.enabled"`, outside the type that owns the section.
fn is_declared(schema: &serde_yaml::Value, raw_path: &str) -> bool {
    let plain = |path: &str| {
        path.to_ascii_lowercase()
            .replace("__", "_")
            .replace(['.', '-'], "_")
    };
    let wanted = plain(raw_path);
    inventory::iter::<ConfigNamespace>
        .into_iter()
        .any(|namespace| {
            namespace.fields.iter().any(|field| {
                let key = format!("{}.{}", namespace.prefix, field.name);
                let parts = key.split('.').map(str::to_owned).collect::<Vec<_>>();
                plain(&key) == wanted && !path_exists(schema, &parts, "")
            })
        })
}

/// One setting in [`ConfigLoader::explain`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExplainedValue {
    /// The key.
    pub key: String,
    /// The value, or `[REDACTED]`.
    pub value: String,
    /// Where the value comes from.
    pub source: String,
}

fn scalar(value: &serde_yaml::Value) -> Option<String> {
    match value {
        serde_yaml::Value::String(text) => Some(text.clone()),
        serde_yaml::Value::Bool(value) => Some(value.to_string()),
        serde_yaml::Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

fn scalar_leaves<'a>(
    value: &'a serde_yaml::Value,
    path: &mut Vec<&'a str>,
    leaves: &mut Vec<(Vec<&'a str>, String)>,
) {
    if let Some(mapping) = value.as_mapping() {
        for (key, value) in mapping {
            path.push(key.as_str().unwrap_or("?"));
            scalar_leaves(value, path, leaves);
            path.pop();
        }
    } else if let Some(text) = scalar(value) {
        leaves.push((path.clone(), text));
    } else if let Some(list) = value.as_sequence().filter(|list| !list.is_empty()) {
        let items = list.iter().filter_map(scalar).collect::<Vec<_>>();
        leaves.push((path.clone(), format!("[{}]", items.join(", "))));
    }
}

/// Errs on the side of hiding. Addresses can hold a password.
fn is_sensitive(key: &str, value: &str) -> bool {
    // A switch such as `allow_credentials` is no secret.
    if matches!(value, "true" | "false") {
        return false;
    }
    let key = key.to_ascii_lowercase();
    [
        "password",
        "secret",
        "token",
        "credential",
        "private",
        "api_key",
        "api-key",
        "apikey",
    ]
    .iter()
    .any(|word| key.contains(word))
        || value.split_once("://").is_some_and(|(_, rest)| {
            rest.split('/')
                .next()
                .is_some_and(|host| host.contains('@'))
        })
}
