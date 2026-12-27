//! The application in the current directory.

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use anyhow::{bail, Context, Result};
use serde_json::Value;
use toml_edit::{Array, DocumentMut, InlineTable, Item, Value as TomlValue};

#[derive(Clone)]
pub(crate) struct Project {
    root: PathBuf,
    manifest: DocumentMut,
}

impl Project {
    pub(crate) fn current() -> Result<Self> {
        Self::at(Path::new("."))
    }

    pub(crate) fn at(root: &Path) -> Result<Self> {
        let path = root.join("Cargo.toml");
        let text = fs::read_to_string(&path).with_context(|| {
            format!(
                "could not read {}; run the command in the directory of the application",
                path.display()
            )
        })?;
        let manifest = text
            .parse::<DocumentMut>()
            .with_context(|| format!("{} is not valid", path.display()))?;
        if manifest
            .get("dependencies")
            .and_then(|dependencies| dependencies.get("scafra"))
            .is_none()
        {
            bail!("{} has no dependency on `scafra`", path.display());
        }
        Ok(Self {
            root: root.to_owned(),
            manifest,
        })
    }

    /// The version is `latest` when the workspace has it.
    pub(crate) fn name_and_version(&self) -> Result<(String, String)> {
        let text = |key: &str| self.manifest["package"][key].as_str().map(str::to_owned);
        let name = text("name").context("`Cargo.toml` has no name")?;
        Ok((name, text("version").unwrap_or_else(|| "latest".to_owned())))
    }

    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    /// The Cargo features of the dependency on `scafra`.
    pub(crate) fn features(&self) -> Vec<String> {
        self.manifest["dependencies"]["scafra"]
            .get("features")
            .and_then(Item::as_array)
            .into_iter()
            .flatten()
            .filter_map(|feature| feature.as_str().map(str::to_owned))
            .collect()
    }

    pub(crate) fn has_feature(&self, name: &str) -> bool {
        self.features().iter().any(|feature| feature == name)
    }

    /// Whether the application has a file with this name for its code.
    pub(crate) fn has_module(&self, name: &str) -> bool {
        ["src/main", "src"].iter().any(|directory| {
            let directory = self.root.join(directory);
            directory.join(format!("{name}.rs")).exists() || directory.join(name).is_dir()
        })
    }

    pub(crate) fn has_web(&self) -> bool {
        // The parts that work without a server.
        const WITHOUT: &[&str] = &[
            "worker",
            "postgres",
            "mysql",
            "sqlite",
            "data",
            "uuid",
            "chrono",
            "decimal",
            "scheduler",
        ];
        self.features()
            .iter()
            .any(|feature| !WITHOUT.contains(&feature.as_str()))
    }

    /// Returns `false` when the feature was there already.
    pub(crate) fn add_feature(&mut self, name: &str) -> Result<bool> {
        self.add_feature_in("dependencies", name)
    }

    pub(crate) fn add_library_feature(&mut self, library: &str, name: &str) -> Result<bool> {
        self.add_feature_of("dependencies", library, name)
    }

    pub(crate) fn has_database(&self) -> bool {
        ["postgres", "mysql", "sqlite", "starter-api"]
            .iter()
            .any(|name| self.has_feature(name))
    }

    fn add_feature_in(&mut self, table: &str, name: &str) -> Result<bool> {
        self.add_feature_of(table, "scafra", name)
    }

    fn add_feature_of(&mut self, table: &str, library: &str, name: &str) -> Result<bool> {
        let dependency = &mut self.manifest[table][library];
        if let Some(version) = dependency.as_str().map(str::to_owned) {
            let mut table = InlineTable::new();
            table.insert("version", version.into());
            *dependency = Item::Value(TomlValue::InlineTable(table));
        }
        let Some(dependency) = dependency.as_table_like_mut() else {
            bail!("the dependency on `{library}` in Cargo.toml has a form that is not supported");
        };
        let features = dependency
            .entry("features")
            .or_insert(Item::Value(TomlValue::Array(Array::new())));
        let Some(features) = features.as_array_mut() else {
            bail!("`features` of `{library}` in Cargo.toml is not a list");
        };
        if features
            .iter()
            .any(|feature| feature.as_str() == Some(name))
        {
            return Ok(false);
        }
        features.push(name);
        Ok(true)
    }

    /// Makes `#[scafra::test]` usable. The source is the same as for the
    /// dependency itself.
    pub(crate) fn add_test_support(&mut self) -> Result<()> {
        if !self.depends_on("dev-dependencies", "scafra") {
            let source = self.source();
            self.table("dev-dependencies")["scafra"] = Item::Value(TomlValue::InlineTable(source));
        }
        self.add_feature_in("dev-dependencies", "test").map(drop)
    }

    /// Makes `scafra_build` usable in `build.rs`.
    pub(crate) fn add_build_support(&mut self) {
        if self.depends_on("build-dependencies", "scafra-build") {
            return;
        }
        let source = self.source_of("scafra-build");
        self.table("build-dependencies")["scafra-build"] =
            Item::Value(TomlValue::InlineTable(source));
    }

    /// Adds an extension of Scafra.
    pub(crate) fn add_library(&mut self, name: &str) {
        if self.depends_on("dependencies", name) {
            return;
        }
        let source = self.source_of(name);
        self.table("dependencies")[name] = Item::Value(TomlValue::InlineTable(source));
    }

    /// Where another crate of Scafra comes from: the same place as `scafra`.
    fn source_of(&self, name: &str) -> InlineTable {
        let mut source = self.source();
        if let Some(path) = source.get("path").and_then(TomlValue::as_str) {
            let path = format!("{}/../{name}", path.trim_end_matches('/'));
            source.insert("path", path.replace("/scafra/../", "/").into());
        }
        source
    }

    pub(crate) fn has_library(&self, name: &str) -> bool {
        self.depends_on("dependencies", name)
    }

    fn depends_on(&self, table: &str, name: &str) -> bool {
        self.manifest
            .get(table)
            .and_then(|dependencies| dependencies.get(name))
            .is_some()
    }

    fn table(&mut self, name: &str) -> &mut Item {
        self.manifest[name].or_insert(toml_edit::table())
    }

    /// Where `scafra` comes from, for its sister crates.
    fn source(&self) -> InlineTable {
        let mut source = InlineTable::new();
        let dependency = &self.manifest["dependencies"]["scafra"];
        if let Some(version) = dependency.as_str() {
            source.insert("version", version.into());
        }
        for key in [
            "path",
            "version",
            "git",
            "branch",
            "tag",
            "rev",
            "workspace",
        ] {
            if let Some(value) = dependency.get(key).and_then(Item::as_value) {
                source.insert(key, value.clone());
            }
        }
        source
    }

    /// Writes `mod name;` in `src/main.rs`, unless it is there.
    pub(crate) fn add_module(&self, name: &str, only_for_tests: bool) -> Result<()> {
        let path = self.root.join("src/main.rs");
        let text = fs::read_to_string(&path)
            .with_context(|| format!("could not read {}", path.display()))?;
        let declaration = format!("mod {name};");
        if text
            .lines()
            .any(|line| line.trim_start_matches("pub ").trim() == declaration)
        {
            return Ok(());
        }
        let addition = if only_for_tests {
            format!("#[cfg(test)]\n{declaration}\n")
        } else {
            format!("{declaration}\n")
        };
        let lines = text.lines().collect::<Vec<_>>();
        // After the comments and attributes of the file, beside the other
        // modules when there are some.
        let position = lines
            .iter()
            .rposition(|line| module(line).is_some_and(|known| known < name))
            .map(|line| line + 1)
            .or_else(|| {
                let first = lines.iter().position(|line| module(line).is_some())?;
                Some(match first.checked_sub(1) {
                    Some(before) if lines[before].starts_with("#[") => before,
                    _ => first,
                })
            })
            .unwrap_or_else(|| {
                lines
                    .iter()
                    .position(|line| !(line.starts_with("//!") || line.starts_with("#![")))
                    .unwrap_or(lines.len())
            });
        let mut result = lines[..position]
            .iter()
            .map(|line| format!("{line}\n"))
            .collect::<String>();
        result.push_str(&addition);
        let rest = &lines[position..];
        if rest.first().is_some_and(|line| {
            !line.is_empty() && !line.contains("mod ") && !line.starts_with("#[cfg(test)]")
        }) {
            result.push('\n');
        }
        for line in rest {
            result.push_str(line);
            result.push('\n');
        }
        fs::write(&path, result).with_context(|| format!("could not write {}", path.display()))
    }

    /// Adds a crate that the generated code uses.
    pub(crate) fn add_dependency(&mut self, name: &str, version: &str, features: &[&str]) {
        if self.depends_on("dependencies", name) {
            return;
        }
        let dependencies = self.table("dependencies");
        if features.is_empty() {
            dependencies[name] = toml_edit::value(version);
            return;
        }
        let mut table = InlineTable::new();
        table.insert("version", version.into());
        table.insert(
            "features",
            TomlValue::Array(features.iter().copied().collect()),
        );
        table.fmt();
        dependencies[name] = Item::Value(TomlValue::InlineTable(table));
    }

    pub(crate) fn save_manifest(&self) -> Result<()> {
        fs::write(self.root.join("Cargo.toml"), self.manifest.to_string())
            .context("could not write Cargo.toml")
    }

    /// Where the configuration is, or where it should be.
    pub(crate) fn configuration(&self) -> PathBuf {
        [
            "application.yaml",
            "application.yml",
            "src/resources/application.yaml",
            "src/resources/application.yml",
        ]
        .into_iter()
        .map(|name| self.root.join(name))
        .find(|path| path.is_file())
        .unwrap_or_else(|| self.root.join("application.yaml"))
    }

    /// Whether files in `src/main` belong to the application without `mod`.
    pub(crate) fn finds_modules(&self) -> bool {
        self.root.join("src/main").is_dir()
    }
}

/// The name in `mod name;`.
fn module(line: &str) -> Option<&str> {
    line.strip_prefix("pub ")
        .unwrap_or(line)
        .strip_prefix("mod ")?
        .strip_suffix(';')
}

fn program(bin: Option<&str>) -> Command {
    let mut command = Command::new("cargo");
    command.args(["run", "--quiet"]);
    if let Some(bin) = bin {
        command.args(["--bin", bin]);
    }
    command.arg("--");
    command
}

/// Builds the application and asks it about itself. It does not start, so it
/// needs no database.
pub(crate) fn describe(bin: Option<&str>) -> Result<Value> {
    ask(bin, "scafra:describe", "graph")
}

/// Runs the application with a question. The answer is JSON with this field.
pub(crate) fn ask(bin: Option<&str>, question: &str, field: &str) -> Result<Value> {
    let output = program(bin)
        .arg(question)
        .stderr(Stdio::inherit())
        .output()
        .context("could not start cargo")?;
    if !output.status.success() {
        bail!("the application could not be described; the reason is above");
    }
    let text = String::from_utf8_lossy(&output.stdout);
    // An application may print something before it answers.
    text.lines()
        .rev()
        .find_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|value| value.get(field).is_some())
        .context("the application did not describe itself; is it started by `#[scafra::main]`?")
}

/// Runs the application with a command of its own, such as `migrate`.
pub(crate) fn run_program(arguments: &[&str]) -> Result<()> {
    let status = program(None)
        .args(arguments)
        .status()
        .context("could not start cargo")?;
    if !status.success() {
        std::process::exit(status.code().unwrap_or(1));
    }
    Ok(())
}
