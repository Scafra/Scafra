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
    workspace: Workspace,
}

/// Where the dependency on `scafra` is written when it is `workspace = true`.
/// The crates of Scafra that are added must then be in the same
/// `[workspace.dependencies]`, or Cargo cannot read the manifest.
#[derive(Clone)]
enum Workspace {
    /// `scafra` is not inherited from a workspace.
    None,
    /// The manifest of the project is the root of the workspace.
    Own,
    /// The root of the workspace is a manifest in a folder above.
    Root {
        path: PathBuf,
        manifest: Box<DocumentMut>,
        changed: bool,
    },
    /// Why the root cannot be changed. No crate of Scafra is added then.
    Unusable(String),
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
        // Only adding a crate of Scafra needs the root, so other commands
        // work without one.
        let workspace = if inherits_scafra(&manifest) {
            workspace_root(root, &manifest)
                .unwrap_or_else(|error| Workspace::Unusable(format!("{error:#}")))
        } else {
            Workspace::None
        };
        Ok(Self {
            root: root.to_owned(),
            manifest,
            workspace,
        })
    }

    /// Fails when a crate of Scafra could not be added, because the root of
    /// the workspace that `scafra` comes from cannot be changed. Call it
    /// before the first file is written.
    pub(crate) fn check_workspace(&self) -> Result<()> {
        match &self.workspace {
            Workspace::Unusable(reason) => bail!("{reason}; nothing was changed"),
            Workspace::None | Workspace::Own | Workspace::Root { .. } => Ok(()),
        }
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
    pub(crate) fn add_build_support(&mut self) -> Result<()> {
        self.add_sister("build-dependencies", "scafra-build")
    }

    /// Adds an extension of Scafra.
    pub(crate) fn add_library(&mut self, name: &str) -> Result<()> {
        self.add_sister("dependencies", name)
    }

    /// Adds another crate of Scafra, from the same place as `scafra`. In a
    /// workspace that is `[workspace.dependencies]`: the crate is written
    /// there too, unless it is there already.
    fn add_sister(&mut self, table: &str, name: &str) -> Result<()> {
        if self.depends_on(table, name) {
            return Ok(());
        }
        let source = match &mut self.workspace {
            Workspace::None => sister(self.source(), name),
            Workspace::Own => {
                add_to_workspace(&mut self.manifest, name)?;
                inherited()
            }
            Workspace::Root {
                manifest, changed, ..
            } => {
                *changed |= add_to_workspace(manifest, name)?;
                inherited()
            }
            Workspace::Unusable(reason) => bail!("{reason}"),
        };
        self.table(table)[name] = Item::Value(TomlValue::InlineTable(source));
        Ok(())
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
        source(&self.manifest["dependencies"]["scafra"])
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

    /// Writes the root of the workspace first: a crate there that no member
    /// uses yet does no harm, while a member that inherits a missing crate
    /// cannot be read by Cargo.
    pub(crate) fn save_manifest(&mut self) -> Result<()> {
        if let Workspace::Root {
            path,
            manifest,
            changed,
        } = &mut self.workspace
        {
            if *changed {
                fs::write(&*path, manifest.to_string())
                    .with_context(|| format!("could not write {}", path.display()))?;
                println!("{}: [workspace.dependencies]", path.display());
                *changed = false;
            }
        }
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

/// Where a dependency comes from: without its features.
fn source(dependency: &Item) -> InlineTable {
    let mut source = InlineTable::new();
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
    // The values keep the spaces of where they were written.
    source.fmt();
    source
}

/// Another crate of Scafra from the same place as `scafra`, which comes from
/// `source`. A path leads to the folder beside it.
fn sister(mut source: InlineTable, name: &str) -> InlineTable {
    if let Some(path) = source.get("path").and_then(TomlValue::as_str) {
        let path = format!("{}/../{name}", path.trim_end_matches('/'));
        source.insert("path", path.replace("/scafra/../", "/").into());
    }
    source
}

/// `{ workspace = true }`
fn inherited() -> InlineTable {
    let mut source = InlineTable::new();
    source.insert("workspace", true.into());
    source
}

fn inherits_scafra(manifest: &DocumentMut) -> bool {
    manifest["dependencies"]["scafra"]
        .get("workspace")
        .and_then(Item::as_bool)
        == Some(true)
}

fn workspace_dependency<'a>(manifest: &'a DocumentMut, name: &str) -> Option<&'a Item> {
    manifest.get("workspace")?.get("dependencies")?.get(name)
}

/// Writes the crate in `[workspace.dependencies]`, from the same place as
/// `scafra` there. What is written there already stays. Returns whether the
/// manifest changed.
fn add_to_workspace(manifest: &mut DocumentMut, name: &str) -> Result<bool> {
    if workspace_dependency(manifest, name).is_some() {
        return Ok(false);
    }
    let scafra = workspace_dependency(manifest, "scafra")
        .context("`scafra` is not in [workspace.dependencies]")?;
    let source = sister(source(scafra), name);
    let Some(dependencies) = manifest["workspace"]["dependencies"].as_table_like_mut() else {
        bail!("[workspace.dependencies] has a form that is not supported");
    };
    dependencies.insert(name, Item::Value(TomlValue::InlineTable(source)));
    Ok(true)
}

/// Finds the root of the workspace as Cargo does: the folder that
/// `package.workspace` names, or else the nearest folder above with a
/// `[workspace]`. Its `[workspace.dependencies]` must have `scafra`.
fn workspace_root(root: &Path, manifest: &DocumentMut) -> Result<Workspace> {
    let member = root.join("Cargo.toml");
    let check = |manifest: &DocumentMut, path: &Path| -> Result<()> {
        if workspace_dependency(manifest, "scafra").is_none() {
            bail!(
                "{} inherits `scafra` with `workspace = true`, but [workspace.dependencies] in {} has no `scafra`",
                member.display(),
                path.display()
            );
        }
        Ok(())
    };
    if manifest.get("workspace").is_some() {
        check(manifest, &member)?;
        return Ok(Workspace::Own);
    }
    let start = crate::filesystem::canonical(root)
        .with_context(|| format!("could not resolve {}", root.display()))?;
    let explicit = manifest
        .get("package")
        .and_then(|package| package.get("workspace"))
        .and_then(Item::as_str);
    let folders: Vec<PathBuf> = match explicit {
        Some(folder) => vec![start.join(folder)],
        None => start.ancestors().skip(1).map(Path::to_owned).collect(),
    };
    for folder in folders {
        let path = folder.join("Cargo.toml");
        if !path.is_file() {
            continue;
        }
        let text = fs::read_to_string(&path)
            .with_context(|| format!("could not read {}", path.display()))?;
        let root_manifest = text
            .parse::<DocumentMut>()
            .with_context(|| format!("{} is not valid", path.display()))?;
        if root_manifest.get("workspace").is_none() {
            continue;
        }
        check(&root_manifest, &path)?;
        let read_only = fs::metadata(&path)
            .with_context(|| format!("could not read {}", path.display()))?
            .permissions()
            .readonly();
        if read_only {
            bail!(
                "{} is the root of the workspace, and it cannot be written",
                path.display()
            );
        }
        return Ok(Workspace::Root {
            path,
            manifest: Box::new(root_manifest),
            changed: false,
        });
    }
    bail!(
        "{} inherits `scafra` with `workspace = true`, but no folder above has a Cargo.toml with [workspace]",
        member.display()
    )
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

#[cfg(test)]
mod tests {
    use super::*;

    fn added(root: &str, name: &str) -> String {
        let mut manifest = root.parse::<DocumentMut>().unwrap();
        assert!(add_to_workspace(&mut manifest, name).unwrap());
        manifest.to_string()
    }

    #[test]
    fn a_crate_in_the_workspace_comes_from_where_scafra_does() {
        let root = "[workspace]\n\n[workspace.dependencies]\n# The framework.\nscafra = \"2.0.1\"\nserde = \"1\"\n";
        assert_eq!(
            added(root, "scafra-cache"),
            format!("{root}scafra-cache = {{ version = \"2.0.1\" }}\n")
        );
        let root = "[workspace.dependencies]\nscafra = { git = \"https://example.com/scafra\", tag = \"v2.0.1\", features = [\"web\"] }\n";
        assert_eq!(
            added(root, "scafra-mail"),
            format!(
                "{root}scafra-mail = {{ git = \"https://example.com/scafra\", tag = \"v2.0.1\" }}\n"
            )
        );
        let root = "[workspace.dependencies]\nscafra = { path = \"../scafra/crates/scafra\", version = \"2\" }\n";
        assert_eq!(
            added(root, "scafra-build"),
            format!(
                "{root}scafra-build = {{ path = \"../scafra/crates/scafra-build\", version = \"2\" }}\n"
            )
        );
    }

    #[test]
    fn a_crate_in_the_workspace_already_stays_as_it_is() {
        let root = "[workspace.dependencies]\nscafra = \"2.0.1\"\nscafra-cache = { version = \"2.0.0\" } # pinned\n";
        let mut manifest = root.parse::<DocumentMut>().unwrap();
        assert!(!add_to_workspace(&mut manifest, "scafra-cache").unwrap());
        assert_eq!(manifest.to_string(), root);
    }
}
