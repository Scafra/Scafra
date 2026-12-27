//! Finds the dependencies with `scafra::module!()`, so that adding a library to
//! `Cargo.toml` is enough.

use std::{collections::BTreeMap, fs, path::Path};

/// Parts of Scafra without components. A published package is not read, so a
/// `scafra-*` package missing here is expected to export `__scafra_module`.
/// The test `every_part_without_components_is_listed` keeps this in step with
/// the crates of the workspace.
const WITHOUT_COMPONENTS: &[&str] = &[
    "scafra-actuator",
    "scafra-bootui",
    "scafra-build",
    "scafra-cli",
    "scafra-config",
    "scafra-core",
    "scafra-data",
    "scafra-dev",
    "scafra-devui",
    "scafra-foundation",
    "scafra-grpc-build",
    "scafra-jobs",
    "scafra-macros",
    "scafra-openapi",
    "scafra-plan",
    "scafra-scheduler",
    "scafra-security",
    "scafra-telemetry",
    "scafra-views",
    "scafra-web",
];

/// The names, as they are written in Rust, of the libraries whose components
/// belong to the application.
///
/// A library in the same repository is read. One from a registry counts when
/// its name begins with `scafra-`; `modules(...)` names all others. Optional
/// dependencies are left out, because the feature may be off.
pub fn library_modules(manifest_dir: &Path) -> Vec<String> {
    let Ok(text) = fs::read_to_string(manifest_dir.join("Cargo.toml")) else {
        return Vec::new();
    };
    let mut shared = None;
    dependencies(&text, "dependencies")
        .into_iter()
        .filter(|(_, value)| !is_true(value, "optional"))
        .filter(|(name, value)| {
            let (directory, value) = if is_true(value, "workspace") {
                let (directory, known) =
                    shared.get_or_insert_with(|| workspace_dependencies(manifest_dir));
                let value = known.get(name).cloned().unwrap_or_default();
                (directory.clone(), value)
            } else {
                (manifest_dir.to_owned(), value.clone())
            };
            match text_of(&value, "path") {
                Some(path) => fs::read_to_string(directory.join(path).join("src/lib.rs"))
                    .is_ok_and(|source| exports_components(&source)),
                None => {
                    let name = text_of(&value, "package").unwrap_or_else(|| name.clone());
                    name.starts_with("scafra-") && !WITHOUT_COMPONENTS.contains(&name.as_str())
                }
            }
        })
        .map(|(name, _)| name.replace('-', "_"))
        .collect()
}

fn exports_components(source: &str) -> bool {
    source
        .lines()
        .any(|line| line.trim_start().starts_with("scafra::module!"))
}

fn workspace_dependencies(manifest_dir: &Path) -> (std::path::PathBuf, BTreeMap<String, String>) {
    manifest_dir
        .ancestors()
        .find_map(|directory| {
            let text = fs::read_to_string(directory.join("Cargo.toml")).ok()?;
            let is_root = text
                .lines()
                .any(|line| line.trim().starts_with("[workspace"));
            is_root.then(|| {
                (
                    directory.to_owned(),
                    dependencies(&text, "workspace.dependencies"),
                )
            })
        })
        .unwrap_or_default()
}

/// Reads one table of `Cargo.toml`. The value is kept as text. Cargo has
/// checked the file, so only its valid forms matter here.
fn dependencies(text: &str, table: &str) -> BTreeMap<String, String> {
    let mut found = BTreeMap::<String, String>::new();
    let mut section = String::new();
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        let line = without_comment(line).trim();
        if let Some(name) = line
            .strip_prefix('[')
            .and_then(|line| line.strip_suffix(']'))
        {
            section = name.trim().to_owned();
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let mut value = value.trim().to_owned();
        while depth(&value) > 0 {
            let Some(next) = lines.next() else { break };
            value.push(' ');
            value.push_str(without_comment(next).trim());
        }
        let key = key.trim();
        let (name, value) = if section == table {
            match key.split_once('.') {
                // `name.workspace = true`
                Some((name, key)) => (name, format!("{} = {value}", key.trim())),
                None => (key, value),
            }
        } else if let Some(name) = section
            .strip_prefix(table)
            .and_then(|name| name.strip_prefix('.'))
        {
            (name, format!("{key} = {value}"))
        } else {
            continue;
        };
        let known = found
            .entry(name.trim().trim_matches('"').to_owned())
            .or_default();
        known.push_str(&value);
        known.push(',');
    }
    found
}

fn without_comment(line: &str) -> &str {
    let mut quote = None;
    for (position, character) in line.char_indices() {
        match (quote, character) {
            (None, '#') => return &line[..position],
            (None, '"' | '\'') => quote = Some(character),
            (Some(open), _) if open == character => quote = None,
            _ => {}
        }
    }
    line
}

/// Open brackets, outside text.
fn depth(value: &str) -> i32 {
    let mut quote = None;
    let mut depth = 0;
    for character in value.chars() {
        match (quote, character) {
            (None, '"' | '\'') => quote = Some(character),
            (Some(open), _) if open == character => quote = None,
            (None, '[' | '{') => depth += 1,
            (None, ']' | '}') => depth -= 1,
            _ => {}
        }
    }
    depth
}

/// What follows `key =` in `{ key = value, ... }`.
fn value_of<'a>(value: &'a str, key: &str) -> Option<&'a str> {
    value.match_indices(key).find_map(|(position, _)| {
        let is_start = value[..position]
            .chars()
            .next_back()
            .is_none_or(|before| matches!(before, ' ' | ',' | '{'));
        let rest = value[position + key.len()..].trim_start();
        Some(rest.strip_prefix('=').filter(|_| is_start)?.trim_start())
    })
}

fn is_true(value: &str, key: &str) -> bool {
    value_of(value, key).is_some_and(|value| value.starts_with("true"))
}

fn text_of(value: &str, key: &str) -> Option<String> {
    let value = value_of(value, key)?;
    let quote = value
        .chars()
        .next()
        .filter(|first| matches!(first, '"' | '\''))?;
    value[1..].split(quote).next().map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A published `scafra-*` package is trusted to export components unless
    /// it is listed, so every crate of the workspace without
    /// `scafra::module!()` must be listed, and no listed crate may have one.
    #[test]
    fn every_part_without_components_is_listed() {
        let crates = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("scafra-build lives in the crates directory");
        let mut without = Vec::new();
        for entry in fs::read_dir(crates).expect("the crates directory is readable") {
            let directory = entry.expect("a crate directory is readable").path();
            let Ok(manifest) = fs::read_to_string(directory.join("Cargo.toml")) else {
                continue;
            };
            let name = manifest
                .lines()
                .find_map(|line| line.trim().strip_prefix("name = "))
                .map(|name| name.trim_matches('"').to_owned())
                .expect("every crate has a name");
            if !name.starts_with("scafra-") {
                continue;
            }
            let source = fs::read_to_string(directory.join("src/lib.rs")).unwrap_or_default();
            if !exports_components(&source) {
                without.push(name);
            }
        }
        without.sort();
        assert!(
            without.len() > 10,
            "the workspace crates were not found: {without:?}"
        );
        assert_eq!(WITHOUT_COMPONENTS, without);
    }

    #[test]
    fn libraries_are_found_in_every_form() {
        let root = std::env::temp_dir().join(format!("scafra-libraries-{}", std::process::id()));
        let write = |path: &str, text: &str| {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        };
        for name in ["first-kit", "second", "third"] {
            write(&format!("{name}/src/lib.rs"), "scafra::module!();\n");
        }
        write("plain/src/lib.rs", "pub struct Plain;\n");
        write(
            "Cargo.toml",
            "[workspace]\nmembers = []\n[workspace.dependencies]\nsecond = { path = \"second\" } # shared\nserde = \"1\"\n",
        );
        write(
            "app/Cargo.toml",
            r#"
[package]
name = "app"

[dependencies]
first-kit = { path = "../first-kit", features = [
    "a", # one
    "b",
] }
second.workspace = true
serde = { workspace = true }
plain = { path = "../plain" }
scafra = { version = "2", features = ["web"] }
scafra-build = "2"
scafra-redis = "2"
sometimes = { path = "../third", optional = true }
renamed = { package = "scafra-mail", version = "2" }

[dependencies.third]
path = "../third"

[dev-dependencies]
scafra-kafka = "2"
"#,
        );
        assert_eq!(
            library_modules(&root.join("app")),
            ["first_kit", "renamed", "scafra_redis", "second", "third"]
        );
        fs::remove_dir_all(root).unwrap();
    }
}
