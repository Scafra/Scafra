//! Modules with `scafra::boundary!()`.
//!
//! What such a module declares or re-exports itself is its public side. Its
//! submodules are internal, also when they are `pub` because Scafra has to
//! reach the components in them.

use std::collections::{BTreeMap, BTreeSet};

use proc_macro2::{Delimiter, TokenStream, TokenTree};
use quote::ToTokens;
use syn::{Item, UseTree};

use crate::{model::SourceFile, types::has_cfg_test};

type Path = Vec<String>;

/// A module with a boundary, and the ones it uses.
#[derive(Debug, Clone, Default)]
pub(crate) struct Module {
    pub(crate) name: String,
    pub(crate) source: String,
    /// Name of the other module, and one place that uses it.
    pub(crate) uses: BTreeMap<String, String>,
}

struct Boundary {
    path: Path,
    /// Submodules that everybody may use.
    open: BTreeSet<String>,
    source: String,
}

/// One module of the crate, in a file or in braces.
struct Scope<'a> {
    path: Path,
    label: &'a str,
    items: Vec<&'a Item>,
}

/// Finds the modules, and every use of the internals of another one.
pub(crate) fn check(files: &[SourceFile]) -> Result<Vec<Module>, Vec<String>> {
    let mut scopes = Vec::new();
    for file in files {
        collect_scopes(
            &file.syntax.items,
            file.module_path.clone(),
            &file.source_label,
            &mut scopes,
        );
    }
    let boundaries = scopes.iter().filter_map(boundary).collect::<Vec<_>>();
    if boundaries.is_empty() {
        return Ok(Vec::new());
    }
    let mut known = BTreeSet::new();
    for scope in &scopes {
        for length in 1..=scope.path.len() {
            known.insert(scope.path[..length].to_vec());
        }
    }

    let mut modules = boundaries
        .iter()
        .map(|boundary| Module {
            name: boundary.path.join("::"),
            source: boundary.source.clone(),
            uses: BTreeMap::new(),
        })
        .collect::<Vec<_>>();
    let mut errors = BTreeSet::new();
    for scope in &scopes {
        let owner = owner(&boundaries, &scope.path);
        let names = Names::of(scope, &known);
        for (written, line) in names.paths(scope) {
            for (index, boundary) in boundaries.iter().enumerate() {
                if !written.starts_with(&boundary.path) || scope.path.starts_with(&boundary.path) {
                    continue;
                }
                let source = format!("{}:{line}", scope.label);
                let internal = written
                    .get(boundary.path.len())
                    .filter(|name| !boundary.open.contains(*name))
                    .filter(|_| known.contains(&written[..=boundary.path.len()]));
                if let Some(internal) = internal {
                    let module = &modules[index].name;
                    errors.insert(crate::with_code(
                        "SCF0130",
                        format!(
                            "`crate::{}` at {source} is internal to the module `{module}`\n  help: use what {} makes public, or add `pub use {internal}::...;` there",
                            written.join("::"),
                            boundary.source.split(':').next().unwrap_or(module),
                        ),
                    ));
                }
                if let Some(owner) = owner.filter(|owner| *owner != index) {
                    let used = modules[index].name.clone();
                    modules[owner].uses.entry(used).or_insert(source);
                }
            }
        }
    }
    if errors.is_empty() {
        Ok(modules)
    } else {
        Err(errors.into_iter().collect())
    }
}

/// The innermost module with a boundary around `path`.
fn owner(boundaries: &[Boundary], path: &[String]) -> Option<usize> {
    (0..boundaries.len())
        .filter(|index| path.starts_with(&boundaries[*index].path))
        .max_by_key(|index| boundaries[*index].path.len())
}

fn collect_scopes<'a>(items: &'a [Item], path: Path, label: &'a str, scopes: &mut Vec<Scope<'a>>) {
    let mut own = Vec::new();
    for item in items {
        match item {
            // Tests may look inside.
            Item::Mod(module) if has_cfg_test(&module.attrs) => {}
            Item::Mod(module) => {
                if let Some((_, items)) = &module.content {
                    let mut path = path.clone();
                    path.push(module.ident.to_string());
                    collect_scopes(items, path, label, scopes);
                }
            }
            item => own.push(item),
        }
    }
    scopes.push(Scope {
        path,
        label,
        items: own,
    });
}

fn boundary(scope: &Scope<'_>) -> Option<Boundary> {
    if scope.path.is_empty() {
        return None;
    }
    let call = scope.items.iter().find_map(|item| match item {
        Item::Macro(call) => call
            .mac
            .path
            .segments
            .last()
            .filter(|segment| segment.ident == "boundary")
            .map(|segment| (segment.ident.span().start().line, &call.mac.tokens)),
        _ => None,
    })?;
    Some(Boundary {
        path: scope.path.clone(),
        open: call
            .1
            .clone()
            .into_iter()
            .filter_map(|token| match token {
                TokenTree::Ident(name) => Some(name.to_string()),
                _ => None,
            })
            .collect(),
        source: format!("{}:{}", scope.label, call.0),
    })
}

/// What the names in one module mean.
struct Names<'a> {
    module: Path,
    known: &'a BTreeSet<Path>,
    /// `None` for items of other crates.
    imports: BTreeMap<String, Option<Path>>,
    globs: Vec<Path>,
}

impl<'a> Names<'a> {
    fn of(scope: &Scope<'_>, known: &'a BTreeSet<Path>) -> Self {
        let mut names = Self {
            module: scope.path.clone(),
            known,
            imports: BTreeMap::new(),
            globs: Vec::new(),
        };
        for item in &scope.items {
            if let Item::Use(item) = item {
                if item.leading_colon.is_none() {
                    names.import(&item.tree, &mut Vec::new());
                }
            }
        }
        names
    }

    fn import(&mut self, tree: &UseTree, path: &mut Path) {
        match tree {
            UseTree::Path(tree) => {
                path.push(tree.ident.to_string());
                self.import(&tree.tree, path);
                path.pop();
            }
            UseTree::Group(tree) => {
                for tree in &tree.items {
                    self.import(tree, path);
                }
            }
            UseTree::Glob(_) => self.globs.extend(self.absolute(path)),
            UseTree::Name(tree) => self.import_as(&tree.ident, &tree.ident, path),
            UseTree::Rename(tree) => self.import_as(&tree.ident, &tree.rename, path),
        }
    }

    fn import_as(&mut self, name: &syn::Ident, alias: &syn::Ident, path: &Path) {
        let mut target = path.clone();
        let mut alias = alias.to_string();
        if name == "self" {
            if alias == "self" {
                alias = target.last().cloned().unwrap_or_default();
            }
        } else {
            target.push(name.to_string());
        }
        let target = self.absolute(&target);
        self.imports.insert(alias, target);
    }

    /// The path from the root of the crate, or `None` for another crate and for
    /// names that are not a module or an import.
    fn absolute(&self, written: &[String]) -> Option<Path> {
        let (first, rest) = written.split_first()?;
        let mut path = match first.as_str() {
            "crate" => Vec::new(),
            "self" => self.module.clone(),
            "super" => self.module[..self.module.len().checked_sub(1)?].to_vec(),
            _ => match self.imports.get(first) {
                Some(target) => target.clone()?,
                None => std::iter::once(&self.module)
                    .chain(&self.globs)
                    .map(|module| [module.as_slice(), std::slice::from_ref(first)].concat())
                    .find(|path| self.known.contains(path))?,
            },
        };
        for segment in rest {
            if segment == "super" {
                path.pop();
            } else {
                path.push(segment.clone());
            }
        }
        Some(path)
    }

    /// Every path in the module, also inside macros, with its line.
    fn paths(&self, scope: &Scope<'_>) -> Vec<(Path, usize)> {
        let mut written = Vec::new();
        for item in &scope.items {
            collect_paths(item.to_token_stream(), &[], &mut written);
        }
        written
            .into_iter()
            .filter_map(|(path, line)| Some((self.absolute(&path)?, line)))
            .collect()
    }
}

/// `a::b::C`, and in `use a::{b, c::D}` each of the names.
fn collect_paths(tokens: TokenStream, prefix: &[String], found: &mut Vec<(Path, usize)>) {
    let mut tokens = tokens.into_iter().peekable();
    // A path that began here, when the last token was a name or `::`.
    let mut path = prefix.to_vec();
    let mut line = 0;
    let mut continues = true;
    let mut has_name = false;
    let mut finish = |path: &mut Path, line: usize, has_name: &mut bool| {
        if std::mem::take(has_name) {
            found.push((std::mem::replace(path, prefix.to_vec()), line));
        } else {
            *path = prefix.to_vec();
        }
    };
    let mut nested = Vec::new();
    while let Some(token) = tokens.next() {
        match token {
            TokenTree::Ident(name) => {
                if !continues {
                    finish(&mut path, line, &mut has_name);
                }
                line = name.span().start().line;
                path.push(name.to_string());
                has_name = true;
                continues = false;
            }
            TokenTree::Punct(point) if point.as_char() == ':' => {
                let joined = matches!(tokens.peek(), Some(TokenTree::Punct(next)) if next.as_char() == ':')
                    && point.spacing() == proc_macro2::Spacing::Joint;
                if joined && (has_name || path.len() == prefix.len()) {
                    tokens.next();
                    if !has_name {
                        // `::other_crate::...` is not in this crate.
                        path = vec!["::".to_owned()];
                        has_name = true;
                    }
                    continues = true;
                } else {
                    finish(&mut path, line, &mut has_name);
                    continues = true;
                }
            }
            TokenTree::Group(group) => {
                if continues && has_name && group.delimiter() == Delimiter::Brace {
                    nested.push((group.stream(), path.clone()));
                    path = prefix.to_vec();
                    has_name = false;
                } else {
                    finish(&mut path, line, &mut has_name);
                    nested.push((group.stream(), Vec::new()));
                }
                continues = true;
            }
            _ => {
                finish(&mut path, line, &mut has_name);
                continues = true;
            }
        }
    }
    finish(&mut path, line, &mut has_name);
    for (tokens, prefix) in nested {
        collect_paths(tokens, &prefix, found);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(module: &str, text: &str) -> SourceFile {
        SourceFile {
            module_path: module
                .split("::")
                .filter(|part| !part.is_empty())
                .map(str::to_owned)
                .collect(),
            source_label: format!("src/{}.rs", module.replace("::", "/")),
            syntax: syn::parse_file(text).unwrap(),
        }
    }

    fn orders() -> Vec<SourceFile> {
        vec![
            file(
                "orders",
                "scafra::boundary!();\npub mod service;\npub use service::OrderService;\npub struct Order;",
            ),
            file("orders::service", "use super::Order; pub struct OrderService;"),
        ]
    }

    fn check_with(module: &str, text: &str) -> Result<Vec<Module>, Vec<String>> {
        let mut files = orders();
        files.push(file(module, text));
        check(&files)
    }

    #[test]
    fn the_public_side_can_be_used() {
        for text in [
            "use crate::orders::{Order, OrderService};",
            "use crate::orders; fn f(_: orders::Order) {}",
            "fn f(_: crate::orders::OrderService) {}",
            "use other::orders::service::Thing;",
            "fn f() { ::orders::service::run() }",
            "#[cfg(test)] mod tests { use crate::orders::service::OrderService; }",
        ] {
            assert!(check_with("billing", text).is_ok(), "{text}");
        }
    }

    #[test]
    fn internals_cannot_be_used_in_any_form() {
        for text in [
            "\nuse crate::orders::service::OrderService;",
            "\nuse crate::orders::{Order, service::OrderService};",
            "\nuse crate::{orders::{service as s}};",
            "\nfn f(_: crate::orders::service::OrderService) {}",
            "use crate::orders;\nfn f(_: orders::service::OrderService) {}",
            "use crate::orders as o;\nfn f() { let x = o::service::run(); }",
            "use crate::orders::*;\nfn f(_: service::OrderService) {}",
            "\nfn f() { println!(\"{}\", crate::orders::service::NAME) }",
            "\nmod inner { fn f(_: super::super::orders::service::OrderService) {} }",
        ] {
            let errors = check_with("billing", text).expect_err(text);
            assert_eq!(errors.len(), 1, "{text}: {errors:?}");
            assert!(errors[0].contains("src/billing.rs:2"), "{errors:?}");
            assert!(errors[0].contains("SCF0130"));
        }
    }

    #[test]
    fn a_submodule_can_be_opened() {
        let files = [
            file("orders", "scafra::boundary!(events);"),
            file("orders::events", "pub struct Placed;"),
            file("billing", "use crate::orders::events::Placed;"),
        ];
        assert!(check(&files).is_ok());
    }

    #[test]
    fn modules_know_what_they_use() {
        let modules =
            check_with("billing", "scafra::boundary!();\nuse crate::orders::Order;").unwrap();
        let billing = modules
            .iter()
            .find(|module| module.name == "billing")
            .unwrap();
        assert_eq!(billing.uses["orders"], "src/billing.rs:2");
    }
}
