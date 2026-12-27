//! `scafra upgrade`: makes the changes to a new version that need no thought,
//! and lists the others.

use std::{
    fs,
    ops::Range,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use proc_macro2::TokenTree;
use syn::{
    parse::{Parse, ParseStream},
    spanned::Spanned,
    visit::Visit,
    Expr, ExprLit, Item, Lit, LitStr, Path as RustPath, Token,
};
use toml_edit::{DocumentMut, Item as TomlItem, TableLike, Value as TomlValue};

use crate::project::Project;

const VERSION: &str = env!("CARGO_PKG_VERSION");
const OLDEST_RUST: (u32, u32) = (1, 94);

/// What was done, and what the developer has to do.
#[derive(Default, Debug)]
struct Report {
    done: Vec<String>,
    left: Vec<String>,
}

/// Shows the changes with `dry_run`, and makes them otherwise.
pub(crate) fn upgrade(project: &Project, dry_run: bool) -> Result<()> {
    let root = project.root();
    let mut report = Report::default();
    let mut writes = Vec::new();
    let mut scheduled = false;

    for path in sources(root)? {
        let name = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .display()
            .to_string();
        let text = read(&path)?;
        let changed = rust(&name, &text, &mut report);
        scheduled |= changed.scheduled;
        if changed.text != text {
            writes.push((path, changed.text));
        }
    }
    for path in configurations(&project.configuration())? {
        let name = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .display()
            .to_string();
        let text = read(&path)?;
        let changed = settings(&name, &text, scheduled, &mut report);
        if changed != text {
            writes.push((path, changed));
        }
    }
    let path = root.join("Cargo.toml");
    let text = read(&path)?;
    let mut document: DocumentMut = text.parse().context("Cargo.toml is not valid")?;
    manifest(&mut document, scheduled, &mut report);
    let changed = document.to_string();
    if changed != text {
        writes.push((path, changed));
    }

    if !dry_run {
        for (path, text) in &writes {
            fs::write(path, text).with_context(|| format!("could not write {}", path.display()))?;
        }
    }
    show(&report, dry_run);
    Ok(())
}

fn show(report: &Report, dry_run: bool) {
    if report.done.is_empty() {
        println!("Nothing to change for Scafra {VERSION}.");
    } else {
        println!("{}:", if dry_run { "Would change" } else { "Changed" });
        for line in &report.done {
            println!("  {line}");
        }
    }
    if !report.left.is_empty() {
        println!("\nFor you to look at:");
        for line in &report.left {
            println!("  {line}");
        }
    }
    if dry_run {
        println!("\nNothing was written. Run it without --dry-run.");
    } else {
        println!(
            "\nNow run `cargo test`, and read docs/upgrading.md for what behaves differently."
        );
    }
}

fn read(path: &Path) -> Result<String> {
    fs::read_to_string(path).with_context(|| format!("could not read {}", path.display()))
}

/// Every Rust file of the application.
fn sources(root: &Path) -> Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    let mut directories = ["src", "tests", "examples", "benches"]
        .map(|name| root.join(name))
        .into_iter()
        .filter(|path| path.is_dir())
        .collect::<Vec<_>>();
    while let Some(directory) = directories.pop() {
        let entries = fs::read_dir(&directory)
            .with_context(|| format!("could not read {}", directory.display()))?;
        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            // Links can lead out of the project.
            if entry.file_type()?.is_dir() {
                directories.push(path);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                found.push(path);
            }
        }
    }
    found.sort();
    Ok(found)
}

/// `application.yaml`, and those of the profiles beside it.
fn configurations(main: &Path) -> Result<Vec<PathBuf>> {
    let Some(directory) = main.parent().filter(|directory| directory.is_dir()) else {
        return Ok(Vec::new());
    };
    let mut found = Vec::new();
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        if name.starts_with("application") && (name.ends_with(".yaml") || name.ends_with(".yml")) {
            found.push(path);
        }
    }
    found.sort();
    Ok(found)
}

struct Rust {
    text: String,
    /// A task was moved to `#[scheduled]`.
    scheduled: bool,
}

/// `register_scheduled_task!("name", 1000, function)`
struct Task {
    name: LitStr,
    interval: Expr,
    function: RustPath,
}

impl Parse for Task {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let name = input.parse()?;
        input.parse::<Token![,]>()?;
        let interval = input.parse()?;
        input.parse::<Token![,]>()?;
        let function = input.parse()?;
        input.parse::<Option<Token![,]>>()?;
        Ok(Self {
            name,
            interval,
            function,
        })
    }
}

struct Source<'a> {
    name: &'a str,
    text: &'a str,
    edits: Vec<(Range<usize>, String)>,
    scheduled: bool,
    report: &'a mut Report,
}

fn rust(name: &str, text: &str, report: &mut Report) -> Rust {
    // Most files have nothing to change, and are not parsed.
    if ![
        "bean",
        "register_scheduled_task",
        "register_health_check",
        "__scafra_graph",
    ]
    .iter()
    .any(|word| text.contains(word))
    {
        return Rust {
            text: text.to_owned(),
            scheduled: false,
        };
    }
    let Ok(file) = syn::parse_file(text) else {
        report
            .left
            .push(format!("{name}: is not valid Rust, and was not read"));
        return Rust {
            text: text.to_owned(),
            scheduled: false,
        };
    };
    let mut source = Source {
        name,
        text,
        edits: Vec::new(),
        scheduled: false,
        report,
    };
    source.visit_file(&file);
    source.items(&file.items);
    source.wrappers(&file.items);
    let (mut edits, scheduled) = (source.edits, source.scheduled);
    edits.sort_by_key(|(range, _)| range.start);
    let mut result = text.to_owned();
    for (range, new) in edits.into_iter().rev() {
        result.replace_range(range, &new);
    }
    Rust {
        text: result,
        scheduled,
    }
}

impl<'ast> Visit<'ast> for Source<'_> {
    fn visit_attribute(&mut self, attribute: &'ast syn::Attribute) {
        let path = attribute.path();
        let ours = path.segments.len() == 1
            || path
                .segments
                .first()
                .is_some_and(|first| first.ident == "scafra");
        if let Some(last) = path
            .segments
            .last()
            .filter(|last| ours && last.ident == "bean")
        {
            self.edits
                .push((last.ident.span().byte_range(), "provides".to_owned()));
            self.done(
                attribute.span().start().line,
                "`#[bean]` is now `#[provides]`",
            );
        }
    }

    fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
        let syn::UseTree::Path(tree) = &item.tree else {
            return;
        };
        if tree.ident != "scafra" {
            return;
        }
        let mut names = Vec::new();
        imported(&tree.tree, &mut names);
        let Some(bean) = names.iter().find(|name| *name == "bean") else {
            return;
        };
        if names.iter().any(|name| name == "provides") {
            self.left(
                bean.span().start().line,
                "remove the import of `bean`; `provides` is imported already",
            );
        } else {
            self.edits
                .push((bean.span().byte_range(), "provides".to_owned()));
        }
    }

    fn visit_item_mod(&mut self, module: &'ast syn::ItemMod) {
        syn::visit::visit_item_mod(self, module);
        if let Some((_, items)) = &module.content {
            self.items(items);
            self.wrappers(items);
        }
    }
}

fn imported(tree: &syn::UseTree, names: &mut Vec<proc_macro2::Ident>) {
    match tree {
        syn::UseTree::Name(name) => names.push(name.ident.clone()),
        syn::UseTree::Rename(name) => names.push(name.ident.clone()),
        syn::UseTree::Group(group) => {
            for tree in &group.items {
                imported(tree, names);
            }
        }
        syn::UseTree::Path(_) | syn::UseTree::Glob(_) => {}
    }
}

impl Source<'_> {
    fn done(&mut self, line: usize, what: &str) {
        self.report
            .done
            .push(format!("{}:{line}: {what}", self.name));
    }

    fn left(&mut self, line: usize, what: &str) {
        self.report
            .left
            .push(format!("{}:{line}: {what}", self.name));
    }

    /// The macros of one module.
    fn items(&mut self, items: &[Item]) {
        for item in items {
            let Item::Macro(call) = item else { continue };
            let Some(name) = call.mac.path.segments.last() else {
                continue;
            };
            let line = call.span().start().line;
            if name.ident == "register_scheduled_task" {
                if !self.task(items, call) {
                    self.left(
                        line,
                        "write `#[scheduled(delay = \"...\")]` on an async function, which can take components",
                    );
                }
            } else if name.ident == "register_health_check" {
                self.left(
                    line,
                    "works as before. A check that needs a component belongs in a `#[provides]` function that takes `scafra::Extension` and calls `health_check`",
                );
            }
        }
    }

    /// Moves a task when it is certain that nothing else uses its function.
    fn task(&mut self, items: &[Item], call: &syn::ItemMacro) -> bool {
        let Ok(task) = call.mac.parse_body::<Task>() else {
            return false;
        };
        let Expr::Lit(ExprLit {
            lit: Lit::Int(interval),
            ..
        }) = &task.interval
        else {
            return false;
        };
        let (Ok(interval), Some(name)) =
            (interval.base10_parse::<u64>(), task.function.get_ident())
        else {
            return false;
        };
        let Some(function) = items.iter().find_map(|item| match item {
            Item::Fn(function) if function.sig.ident == *name => Some(function),
            _ => None,
        }) else {
            return false;
        };
        let used = self
            .text
            .parse()
            .map_or(0, |tokens| count(tokens, &name.to_string()));
        if used != 2 || !function.sig.inputs.is_empty() || function.sig.asyncness.is_some() {
            return false;
        }

        let start = match &function.vis {
            syn::Visibility::Inherited => function.sig.span().byte_range().start,
            visibility => visibility.span().byte_range().start,
        };
        let column = self.text[..start]
            .rfind('\n')
            .map_or(start, |line| start - line - 1);
        self.edits.push((
            start..start,
            format!(
                "#[scafra::scheduled(name = {}, delay = \"{}\")]\n{:column$}",
                task.name.token(),
                duration(interval),
                "",
            ),
        ));
        let keyword = function.sig.fn_token.span.byte_range().start;
        self.edits.push((keyword..keyword, "async ".to_owned()));
        let mut range = call.span().byte_range();
        // With the empty line that it had.
        let rest = &self.text[range.end..];
        range.end += rest.len() - rest.trim_start_matches(['\n', '\r']).len();
        if range.end == self.text.len() {
            range.start = self.text[..range.start].trim_end().len();
            range.end -= usize::from(self.text.ends_with('\n'));
        }
        self.edits.push((range, String::new()));
        self.scheduled = true;
        self.done(
            call.span().start().line,
            "`register_scheduled_task!` is now `#[scheduled]`",
        );
        self.left(
            function.span().start().line,
            &format!("`{name}` ran on a thread of its own. If it waits or takes long, call that part with `tokio::task::spawn_blocking`"),
        );
        true
    }

    /// Structs that only gave a type of another crate a name here.
    fn wrappers(&mut self, items: &[Item]) {
        for item in items {
            let Item::Fn(function) = item else { continue };
            if !function.attrs.iter().any(|attribute| {
                attribute
                    .path()
                    .segments
                    .last()
                    .is_some_and(|last| last.ident == "bean")
            }) {
                continue;
            }
            let syn::ReturnType::Type(_, output) = &function.sig.output else {
                continue;
            };
            let Some(wrapper) = items.iter().find_map(|item| match item {
                Item::Struct(wrapper)
                    if wrapper.fields.len() == 1
                        && names(output).contains(&wrapper.ident.to_string()) =>
                {
                    Some(wrapper)
                }
                _ => None,
            }) else {
                continue;
            };
            let Some(field) = wrapper.fields.iter().next() else {
                continue;
            };
            let inside = names(&field.ty);
            let local = items.iter().any(|item| match item {
                Item::Struct(item) => inside.contains(&item.ident.to_string()),
                Item::Enum(item) => inside.contains(&item.ident.to_string()),
                _ => false,
            });
            // One that closes something when the application stops has a reason.
            let closes = items.iter().any(|item| match item {
                Item::Impl(implementation) => {
                    implementation.trait_.is_some()
                        && names(&implementation.self_ty).contains(&wrapper.ident.to_string())
                }
                _ => false,
            });
            if !local && !closes {
                self.left(
                    wrapper.span().start().line,
                    &format!(
                        "`{}` can go if it only wraps a type of another crate: `#[provides]` returns such types directly",
                        wrapper.ident
                    ),
                );
            }
        }
    }
}

/// Every name in a type.
fn names(ty: &syn::Type) -> Vec<String> {
    struct Names(Vec<String>);
    impl Visit<'_> for Names {
        fn visit_path_segment(&mut self, segment: &syn::PathSegment) {
            self.0.push(segment.ident.to_string());
            syn::visit::visit_path_segment(self, segment);
        }
    }
    let mut names = Names(Vec::new());
    names.visit_type(ty);
    names.0
}

fn count(tokens: proc_macro2::TokenStream, name: &str) -> usize {
    tokens
        .into_iter()
        .map(|token| match token {
            TokenTree::Group(group) => count(group.stream(), name),
            TokenTree::Ident(ident) => usize::from(ident == name),
            TokenTree::Punct(_) | TokenTree::Literal(_) => 0,
        })
        .sum()
}

fn duration(milliseconds: u64) -> String {
    for (unit, size) in [("h", 3_600_000), ("m", 60_000), ("s", 1_000)] {
        if milliseconds > 0 && milliseconds.is_multiple_of(size) {
            return format!("{}{unit}", milliseconds / size);
        }
    }
    format!("{milliseconds}ms")
}

/// Sections with a new name. Comments and the order stay.
fn settings(name: &str, text: &str, scheduled: bool, report: &mut Report) -> String {
    let Ok(values) = serde_yaml::from_str::<serde_yaml::Value>(text) else {
        report
            .left
            .push(format!("{name}: is not valid YAML, and was not read"));
        return text.to_owned();
    };
    if values.get("bootui").is_some() {
        report.left.push(format!(
            "{name}: `bootui` works as before. The feature `devui` replaces it, and needs no settings"
        ));
    }
    let Some(scheduler) = values.get("scheduler") else {
        return text.to_owned();
    };
    if !scheduled {
        return text.to_owned();
    }
    let mut section = String::from("jobs:\n");
    // Without this setting nothing ran before, and everything does now.
    let enabled = scheduler
        .get("enabled")
        .and_then(serde_yaml::Value::as_bool)
        .unwrap_or(false);
    section.push_str(&format!("  enabled: {enabled}\n"));
    if let Some(tasks) = scheduler
        .get("tasks")
        .and_then(serde_yaml::Value::as_mapping)
    {
        section.push_str("  tasks:\n");
        for (task, values) in tasks {
            let Some(task) = task.as_str() else { continue };
            section.push_str(&format!("    {}:\n", serde_json::Value::from(task)));
            if let Some(enabled) = values.get("enabled").and_then(serde_yaml::Value::as_bool) {
                section.push_str(&format!("      enabled: {enabled}\n"));
            }
            if let Some(interval) = values
                .get("interval_ms")
                .and_then(serde_yaml::Value::as_u64)
            {
                section.push_str(&format!("      delay: {}\n", duration(interval)));
            }
        }
    }
    report
        .done
        .push(format!("{name}: `scheduler` is now `jobs`"));
    replace_section(text, "scheduler", &section)
}

fn replace_section(text: &str, name: &str, section: &str) -> String {
    let mut result = String::new();
    let mut inside = false;
    for line in text.split_inclusive('\n') {
        let starts = line
            .strip_prefix(name)
            .is_some_and(|rest| rest.starts_with(':'));
        if starts {
            inside = true;
            result.push_str(section);
        } else if inside && (line.starts_with([' ', '\t']) || line.trim().is_empty()) {
            if line.trim().is_empty() {
                result.push_str(line);
            }
        } else {
            inside = false;
            result.push_str(line);
        }
    }
    result
}

fn manifest(document: &mut DocumentMut, scheduled: bool, report: &mut Report) {
    for table in ["dependencies", "dev-dependencies", "build-dependencies"] {
        if let Some(table) = document
            .get_mut(table)
            .and_then(TomlItem::as_table_like_mut)
        {
            versions(table, scheduled, report);
        }
    }
    let inherited = document
        .get_mut("workspace")
        .and_then(|workspace| workspace.get_mut("dependencies"))
        .and_then(TomlItem::as_table_like_mut);
    if let Some(table) = inherited {
        versions(table, scheduled, report);
    }
    let rust = document
        .get_mut("package")
        .and_then(|package| package.get_mut("rust-version"));
    if let Some(rust) = rust {
        let old = rust.as_str().unwrap_or_default().to_owned();
        let mut parts = old.split('.').map(|part| part.parse::<u32>().unwrap_or(0));
        let version = (parts.next().unwrap_or(0), parts.next().unwrap_or(0));
        if version > (0, 0) && version < OLDEST_RUST {
            let new = format!("{}.{}", OLDEST_RUST.0, OLDEST_RUST.1);
            *rust = toml_edit::value(&new);
            report
                .done
                .push(format!("Cargo.toml: `rust-version` {old} is now {new}"));
        }
    }
}

fn versions(table: &mut dyn TableLike, scheduled: bool, report: &mut Report) {
    for (name, dependency) in table.iter_mut() {
        let name = name.get().to_owned();
        if name != "scafra" && !name.starts_with("scafra-") {
            continue;
        }
        let version = if dependency.is_str() {
            Some(&mut *dependency)
        } else if dependency.get("version").is_some() {
            dependency.get_mut("version")
        } else {
            // From a directory or from Git.
            None
        };
        if let Some(version) = version {
            let old = version.as_str().unwrap_or_default().to_owned();
            if old != VERSION {
                *version = toml_edit::value(VERSION);
                report
                    .done
                    .push(format!("Cargo.toml: `{name}` {old} is now {VERSION}"));
            }
        }
        let features = dependency
            .get_mut("features")
            .and_then(TomlItem::as_array_mut);
        let Some(features) = features.filter(|_| name == "scafra" && scheduled) else {
            continue;
        };
        if features
            .iter()
            .any(|feature| feature.as_str() == Some("jobs"))
        {
            continue;
        }
        let old = features
            .iter()
            .position(|feature| feature.as_str() == Some("scheduler"));
        if let Some(old) = old {
            features.remove(old);
        }
        features.push(TomlValue::from("jobs"));
        report
            .done
            .push("Cargo.toml: the feature `jobs`".to_owned());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_certain_is_changed_and_the_rest_is_listed() {
        let mut report = Report::default();
        let changed = rust(
            "src/main.rs",
            r#"use scafra::{bean, AsyncResource};

/// Every minute.
pub fn tick() {}

scafra::register_scheduled_task!("clean.up", 60_000, tick);

fn busy() {}
scafra::register_scheduled_task!("busy", 1500, busy);

pub struct Pool {
    pool: sqlx::PgPool,
}

#[bean]
pub fn pool() -> Result<Pool, Error> {
    busy();
}
"#,
            &mut report,
        );
        assert!(changed.scheduled);
        assert_eq!(
            changed.text,
            r#"use scafra::{provides, AsyncResource};

/// Every minute.
#[scafra::scheduled(name = "clean.up", delay = "1m")]
pub async fn tick() {}

fn busy() {}
scafra::register_scheduled_task!("busy", 1500, busy);

pub struct Pool {
    pool: sqlx::PgPool,
}

#[provides]
pub fn pool() -> Result<Pool, Error> {
    busy();
}
"#
        );
        assert_eq!(report.done.len(), 2, "{report:?}");
        assert_eq!(report.left.len(), 3, "{report:?}");
        assert!(report.left[1].starts_with("src/main.rs:9: write"));
        assert!(report.left[2].contains("`Pool` can go"));

        // The second time there is nothing to do.
        let mut report = Report::default();
        assert_eq!(rust("a", &changed.text, &mut report).text, changed.text);
        assert!(report.done.is_empty());
    }

    #[test]
    fn a_section_moves_and_the_comments_around_it_stay() {
        let mut report = Report::default();
        let text = "# One.\nscheduler:\n  enabled: true\n  tasks:\n    a.b:\n      interval_ms: 90000\n\n# Two.\nserver:\n  port: 1\n";
        assert_eq!(
            settings("application.yaml", text, true, &mut report),
            "# One.\njobs:\n  enabled: true\n  tasks:\n    \"a.b\":\n      delay: 90s\n\n# Two.\nserver:\n  port: 1\n"
        );
    }

    #[test]
    fn versions_and_features_follow() {
        let mut document: DocumentMut = "[package]\nrust-version = \"1.75\"\n\n[dependencies]\nscafra = { version = \"0.1\", features = [\"web\", \"scheduler\"] }\nscafra-core = \"0.1\"\nscafra-web = { path = \"x\" }\nserde = \"1\"\n"
            .parse()
            .unwrap();
        manifest(&mut document, true, &mut Report::default());
        assert_eq!(
            document.to_string(),
            format!("[package]\nrust-version = \"1.94\"\n\n[dependencies]\nscafra = {{ version = \"{VERSION}\", features = [\"web\", \"jobs\"] }}\nscafra-core = \"{VERSION}\"\nscafra-web = {{ path = \"x\" }}\nserde = \"1\"\n")
        );
    }
}
