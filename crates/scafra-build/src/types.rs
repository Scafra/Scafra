//! Resolves the types written in application source to one canonical path.
//!
//! The graph identifies a component by its full path, not by the last segment
//! of its name. Two `Client` types in different modules are therefore different
//! graph entries, and an import, a re-export or a qualified path all lead to the
//! same entry.

use std::collections::{BTreeMap, BTreeSet};

use syn::{GenericArgument, Item, PathArguments, Type, TypeParamBound, UseTree};

use crate::model::SourceFile;

const MAX_ALIAS_DEPTH: usize = 16;

/// Types that are always in scope and are left as written.
const STD_PRELUDE: &[&str] = &[
    "String", "Option", "Result", "Vec", "Box", "Send", "Sync", "bool", "char", "str", "u8", "u16",
    "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128", "isize", "f32", "f64",
];

/// Names exported by `scafra::prelude::*` that take part in the graph.
const SCAFRA_PRELUDE: &[(&str, &str)] = &[
    ("Arc", "::std::sync::Arc"),
    ("Settings", "::scafra::config::Settings"),
    ("LiveSettings", "::scafra::config::LiveSettings"),
    ("ScafraConfig", "::scafra::config::ScafraConfig"),
    ("Db", "::scafra::data::Db"),
    ("PgPool", "::scafra::data::DefaultPool"),
    ("SqlitePool", "::scafra::data::DefaultPool"),
    ("MySqlPool", "::scafra::data::DefaultPool"),
    ("Databases", "::scafra::data::Databases"),
    ("Crud", "::scafra::data::Crud"),
    ("Lazy", "::scafra::core::Lazy"),
    ("Tasks", "::scafra::tasks::Tasks"),
    ("Events", "::scafra::events::Events"),
    ("Jobs", "::scafra::jobs::Jobs"),
    ("JobQueue", "::scafra::queue::JobQueue"),
    ("Clock", "::scafra::clock::Clock"),
    ("Meter", "::scafra::measure::Meter"),
    ("Audit", "::scafra::security::Audit"),
    ("Passwords", "::scafra::security::Passwords"),
];

/// Different public paths to the same Scafra type.
const SCAFRA_ALIASES: &[(&str, &str)] = &[
    ("::scafra::Lazy", "::scafra::core::Lazy"),
    ("::scafra::Tasks", "::scafra::tasks::Tasks"),
    ("::scafra::Meter", "::scafra::measure::Meter"),
    ("::scafra::Events", "::scafra::events::Events"),
    ("::scafra::Jobs", "::scafra::jobs::Jobs"),
    ("::scafra::JobQueue", "::scafra::queue::JobQueue"),
    ("::scafra::jobs::JobQueue", "::scafra::queue::JobQueue"),
    ("::scafra::Clock", "::scafra::clock::Clock"),
    ("::scafra::Audit", "::scafra::security::Audit"),
    ("::scafra::Passwords", "::scafra::security::Passwords"),
    ("::scafra::Settings", "::scafra::config::Settings"),
    ("::scafra::LiveSettings", "::scafra::config::LiveSettings"),
    ("::scafra::ScafraConfig", "::scafra::config::ScafraConfig"),
    ("::scafra::data::PgPool", "::scafra::data::DefaultPool"),
    (
        "::scafra::data::sqlx::PgPool",
        "::scafra::data::DefaultPool",
    ),
    ("::sqlx::PgPool", "::scafra::data::DefaultPool"),
    ("::sqlx::postgres::PgPool", "::scafra::data::DefaultPool"),
    ("::scafra::data::SqlitePool", "::scafra::data::DefaultPool"),
    ("::sqlx::SqlitePool", "::scafra::data::DefaultPool"),
    ("::scafra::data::MySqlPool", "::scafra::data::DefaultPool"),
    ("::sqlx::MySqlPool", "::scafra::data::DefaultPool"),
    ("::alloc::sync::Arc", "::std::sync::Arc"),
];

/// `Settings<T>` as it is written before `::load`.
pub(crate) fn with_turbofish(key: &str) -> String {
    key.replacen('<', "::<", 1)
}

/// One module, either a source file or an inline `mod name { ... }`.
pub(crate) struct Scope<'a> {
    pub(crate) module: String,
    pub(crate) source_label: &'a str,
    pub(crate) items: &'a [Item],
}

#[derive(Default)]
struct ModuleNames {
    declared: BTreeSet<String>,
    aliases: BTreeMap<String, Type>,
    imports: BTreeMap<String, Vec<String>>,
    globs: Vec<Vec<String>>,
}

pub(crate) struct Resolver {
    modules: BTreeMap<String, ModuleNames>,
    library_aliases: BTreeMap<String, String>,
}

/// The result of reading one dependency or output type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResolvedType {
    /// Canonical identity, for example `dyn crate::orders::OrderRepository`.
    pub(crate) key: String,
    /// The type was written as `Arc<T>`; `key` describes `T`.
    pub(crate) shared: bool,
}

pub(crate) fn scopes(files: &[SourceFile]) -> Vec<Scope<'_>> {
    let mut result = Vec::new();
    for file in files {
        if has_cfg_test(&file.syntax.attrs) {
            continue;
        }
        collect_scopes(
            module_name(&file.module_path),
            &file.source_label,
            &file.syntax.items,
            &mut result,
        );
    }
    result
}

fn collect_scopes<'a>(
    module: String,
    source_label: &'a str,
    items: &'a [Item],
    result: &mut Vec<Scope<'a>>,
) {
    for item in items {
        if let Item::Mod(inline) = item {
            if has_cfg_test(&inline.attrs) {
                continue;
            }
            if let Some((_, items)) = &inline.content {
                collect_scopes(
                    format!("{module}::{}", inline.ident),
                    source_label,
                    items,
                    result,
                );
            }
        }
    }
    result.push(Scope {
        module,
        source_label,
        items,
    });
}

fn module_name(path: &[String]) -> String {
    if path.is_empty() {
        "crate".to_owned()
    } else {
        format!("crate::{}", path.join("::"))
    }
}

/// Items compiled only for tests are not part of the application graph.
pub(crate) fn has_cfg_test(attributes: &[syn::Attribute]) -> bool {
    attributes.iter().any(|attribute| {
        attribute.path().is_ident("cfg")
            && attribute
                .parse_args::<syn::Path>()
                .is_ok_and(|path| path.is_ident("test"))
    })
}

impl Resolver {
    pub(crate) fn new(scopes: &[Scope<'_>], library_aliases: BTreeMap<String, String>) -> Self {
        let mut modules = BTreeMap::<String, ModuleNames>::new();
        for scope in scopes {
            // Make every parent module known, also when it only exists as a
            // directory of files.
            let mut parent = scope.module.as_str();
            while let Some((outer, name)) = parent.rsplit_once("::") {
                modules
                    .entry(outer.to_owned())
                    .or_default()
                    .declared
                    .insert(name.to_owned());
                parent = outer;
            }
            let names = modules.entry(scope.module.clone()).or_default();
            for item in scope.items {
                match item {
                    Item::Struct(item) => {
                        names.declared.insert(item.ident.to_string());
                    }
                    Item::Enum(item) => {
                        names.declared.insert(item.ident.to_string());
                    }
                    Item::Union(item) => {
                        names.declared.insert(item.ident.to_string());
                    }
                    Item::Trait(item) => {
                        names.declared.insert(item.ident.to_string());
                    }
                    Item::Mod(item) => {
                        names.declared.insert(item.ident.to_string());
                    }
                    Item::Type(item) if item.generics.params.is_empty() => {
                        names
                            .aliases
                            .insert(item.ident.to_string(), (*item.ty).clone());
                    }
                    Item::Type(item) => {
                        names.declared.insert(item.ident.to_string());
                    }
                    Item::Use(item) => {
                        let mut prefix = Vec::new();
                        if item.leading_colon.is_some() {
                            prefix.push(String::new());
                        }
                        collect_use(&item.tree, &prefix, names);
                    }
                    _ => {}
                }
            }
        }
        Self {
            modules,
            library_aliases,
        }
    }

    /// Resolves a type and separates an outer `Arc<...>` from the identity.
    pub(crate) fn resolve(&self, module: &str, ty: &Type) -> Result<ResolvedType, String> {
        let ty = unwrap_groups(ty);
        if let Type::Path(path) = ty {
            if path.qself.is_none() {
                let base = self.resolve_path_name(module, &path.path);
                if base == "::std::sync::Arc" || base == "Arc" {
                    let Some(segment) = path.path.segments.last() else {
                        return Err("graph dependency must name a concrete type".to_owned());
                    };
                    let inner = single_generic(&segment.arguments)
                        .ok_or("shared graph dependencies must use `Arc<T>`")?;
                    return Ok(ResolvedType {
                        key: self.type_key(module, inner)?,
                        shared: true,
                    });
                }
            }
        }
        if matches!(ty, Type::TraitObject(_)) {
            return Err("a trait must be injected as `Arc<dyn Trait>`".to_owned());
        }
        Ok(ResolvedType {
            key: self.type_key(module, ty)?,
            shared: false,
        })
    }

    /// Writes a type with absolute paths. The text is both the identity in the
    /// graph and valid Rust for the generated module.
    pub(crate) fn type_key(&self, module: &str, ty: &Type) -> Result<String, String> {
        self.type_key_at(module, ty, 0)
    }

    fn type_key_at(&self, module: &str, ty: &Type, depth: usize) -> Result<String, String> {
        if depth > MAX_ALIAS_DEPTH {
            return Err("type aliases are nested too deeply".to_owned());
        }
        match unwrap_groups(ty) {
            Type::Path(path) => {
                if path.qself.is_some() {
                    return Err(format!(
                        "`{}` uses a qualified self type; name the concrete type instead",
                        display_type(ty)
                    ));
                }
                let base = self.resolve_path_name(module, &path.path);
                if let Some((owner, name)) = base.rsplit_once("::") {
                    if let Some(alias) = self
                        .modules
                        .get(owner)
                        .and_then(|names| names.aliases.get(name))
                    {
                        return self.type_key_at(owner, alias, depth + 1);
                    }
                }
                let arguments = path
                    .path
                    .segments
                    .last()
                    .map(|segment| &segment.arguments)
                    .unwrap_or(&PathArguments::None);
                let arguments = match arguments {
                    PathArguments::None => String::new(),
                    PathArguments::AngleBracketed(arguments) => {
                        let arguments = arguments
                            .args
                            .iter()
                            .map(|argument| match argument {
                                GenericArgument::Type(ty) => {
                                    self.type_key_at(module, ty, depth + 1)
                                }
                                GenericArgument::Lifetime(lifetime) => Ok(lifetime.to_string()),
                                GenericArgument::Const(expression) => {
                                    Ok(tokens_to_string(expression))
                                }
                                other => Err(format!(
                                    "generic argument `{}` is not supported in the graph",
                                    tokens_to_string(other)
                                )),
                            })
                            .collect::<Result<Vec<_>, _>>()?;
                        format!("<{}>", arguments.join(", "))
                    }
                    PathArguments::Parenthesized(_) => {
                        return Err(format!(
                            "`{}` is a function type; wrap it in a struct",
                            display_type(ty)
                        ))
                    }
                };
                Ok(format!("{base}{arguments}"))
            }
            Type::TraitObject(object) => {
                let mut bounds = Vec::new();
                for bound in &object.bounds {
                    match bound {
                        TypeParamBound::Trait(bound) => {
                            let path = Type::Path(syn::TypePath {
                                qself: None,
                                path: bound.path.clone(),
                            });
                            bounds.push(self.type_key_at(module, &path, depth + 1)?);
                        }
                        TypeParamBound::Lifetime(lifetime) => bounds.push(lifetime.to_string()),
                        _ => return Err("unsupported trait object bound".to_owned()),
                    }
                }
                Ok(format!("dyn {}", bounds.join(" + ")))
            }
            Type::Tuple(tuple) => {
                let mut elements = tuple
                    .elems
                    .iter()
                    .map(|element| self.type_key_at(module, element, depth + 1))
                    .collect::<Result<Vec<_>, _>>()?;
                if elements.len() == 1 {
                    elements.push(String::new());
                }
                Ok(format!("({})", elements.join(", ").trim_end()))
            }
            Type::Reference(_) => Err(format!(
                "`{}` is a reference; inject an owned value or `Arc<T>`",
                display_type(ty)
            )),
            Type::ImplTrait(_) => Err(format!(
                "`{}` is not a concrete type; use `Arc<dyn Trait>`",
                display_type(ty)
            )),
            other => Err(format!(
                "`{}` cannot be injected; use a named type",
                display_type(other)
            )),
        }
    }

    /// Resolves the path of a type or trait without its generic arguments.
    pub(crate) fn resolve_path_name(&self, module: &str, path: &syn::Path) -> String {
        let mut segments = path
            .segments
            .iter()
            .map(|segment| segment.ident.to_string())
            .collect::<Vec<_>>();
        if path.leading_colon.is_some() {
            segments.insert(0, String::new());
        }
        let resolved = self.resolve_segments(module, &segments, 0);
        self.canonical_alias(resolved)
    }

    fn canonical_alias(&self, path: String) -> String {
        if let Some(target) = self.library_aliases.get(&path) {
            return target.clone();
        }
        for (alias, target) in SCAFRA_ALIASES {
            if *alias == path {
                return (*target).to_owned();
            }
        }
        if let Some(name) = path.strip_prefix("::scafra::prelude::") {
            if let Some((_, target)) = SCAFRA_PRELUDE.iter().find(|(known, _)| *known == name) {
                return (*target).to_owned();
            }
        }
        path
    }

    fn resolve_segments(&self, module: &str, segments: &[String], depth: usize) -> String {
        let Some(first) = segments.first() else {
            return String::new();
        };
        let written = || segments.join("::");
        if depth > MAX_ALIAS_DEPTH {
            return written();
        }
        match first.as_str() {
            // `::krate::Type`
            "" => written(),
            "crate" => self.follow(segments.to_vec(), depth),
            "self" => {
                let mut path = split(module);
                path.extend_from_slice(&segments[1..]);
                self.follow(path, depth)
            }
            "super" => {
                let mut path = split(module);
                let mut rest = segments;
                while rest.first().is_some_and(|segment| segment == "super") {
                    path.pop();
                    rest = &rest[1..];
                }
                path.extend_from_slice(rest);
                self.follow(path, depth)
            }
            name => {
                if let Some(resolved) = self.lookup(module, name, &segments[1..], depth) {
                    return resolved;
                }
                if segments.len() == 1 && STD_PRELUDE.contains(&name) {
                    return name.to_owned();
                }
                if segments.len() == 1 {
                    // An unknown bare name. Keep it readable for diagnostics.
                    return name.to_owned();
                }
                format!("::{}", written())
            }
        }
    }

    /// Finds a name declared in or imported into one module.
    fn lookup(&self, module: &str, name: &str, rest: &[String], depth: usize) -> Option<String> {
        let names = self.modules.get(module)?;
        if names.declared.contains(name) || names.aliases.contains_key(name) {
            let mut path = split(module);
            path.push(name.to_owned());
            path.extend_from_slice(rest);
            return Some(if rest.is_empty() {
                path.join("::")
            } else {
                self.follow(path, depth + 1)
            });
        }
        if let Some(import) = names.imports.get(name) {
            let mut path = import.clone();
            path.extend_from_slice(rest);
            return Some(self.resolve_import(module, &path, depth + 1));
        }
        for glob in &names.globs {
            let target = self.resolve_import(module, glob, depth + 1);
            if target == "::scafra::prelude" {
                if let Some((_, target)) = SCAFRA_PRELUDE.iter().find(|(known, _)| *known == name) {
                    let mut path = (*target).to_owned();
                    for segment in rest {
                        path.push_str("::");
                        path.push_str(segment);
                    }
                    return Some(path);
                }
            } else if target != module && target.starts_with("crate") && depth < MAX_ALIAS_DEPTH {
                if let Some(resolved) = self.lookup(&target, name, rest, depth + 1) {
                    return Some(resolved);
                }
            }
        }
        None
    }

    fn resolve_import(&self, module: &str, path: &[String], depth: usize) -> String {
        let Some(first) = path.first() else {
            return String::new();
        };
        if depth > MAX_ALIAS_DEPTH {
            return path.join("::");
        }
        match first.as_str() {
            "" | "crate" | "self" | "super" => self.resolve_segments(module, path, depth),
            name => {
                // A module declared next to the import wins over an external
                // crate, as in the compiler.
                let local = self
                    .modules
                    .get(module)
                    .is_some_and(|names| names.declared.contains(name));
                if local {
                    let mut resolved = split(module);
                    resolved.extend_from_slice(path);
                    self.follow(resolved, depth)
                } else {
                    format!("::{}", path.join("::"))
                }
            }
        }
    }

    /// Follows re-exports of an absolute crate path.
    fn follow(&self, path: Vec<String>, depth: usize) -> String {
        if depth > MAX_ALIAS_DEPTH || path.len() < 2 {
            return path.join("::");
        }
        for index in 1..path.len() {
            let owner = path[..index].join("::");
            let name = &path[index];
            let Some(names) = self.modules.get(&owner) else {
                break;
            };
            if names.declared.contains(name) || names.aliases.contains_key(name) {
                continue;
            }
            if let Some(resolved) = self.lookup(&owner, name, &path[index + 1..], depth + 1) {
                return resolved;
            }
            break;
        }
        path.join("::")
    }

    /// Public re-exports of a library, as pairs of alias and declaration.
    pub(crate) fn re_exports(&self) -> Vec<(String, String)> {
        let mut result = Vec::new();
        for (module, names) in &self.modules {
            for (name, import) in &names.imports {
                let target = self.resolve_import(module, import, 0);
                if target.starts_with("crate") {
                    result.push((format!("{module}::{name}"), target));
                }
            }
            for glob in &names.globs {
                let target = self.resolve_import(module, glob, 0);
                if let Some(names) = self.modules.get(&target) {
                    for name in &names.declared {
                        result.push((format!("{module}::{name}"), format!("{target}::{name}")));
                    }
                }
            }
        }
        result
    }
}

fn collect_use(tree: &UseTree, prefix: &[String], names: &mut ModuleNames) {
    match tree {
        UseTree::Path(path) => {
            let mut prefix = prefix.to_vec();
            prefix.push(path.ident.to_string());
            collect_use(&path.tree, &prefix, names);
        }
        UseTree::Name(name) => {
            let ident = name.ident.to_string();
            if ident == "self" {
                if let Some(last) = prefix.last() {
                    names.imports.insert(last.clone(), prefix.to_vec());
                }
            } else {
                let mut path = prefix.to_vec();
                path.push(ident.clone());
                names.imports.insert(ident, path);
            }
        }
        UseTree::Rename(rename) => {
            let mut path = prefix.to_vec();
            if rename.ident != "self" {
                path.push(rename.ident.to_string());
            }
            names.imports.insert(rename.rename.to_string(), path);
        }
        UseTree::Glob(_) => names.globs.push(prefix.to_vec()),
        UseTree::Group(group) => {
            for tree in &group.items {
                collect_use(tree, prefix, names);
            }
        }
    }
}

pub(crate) fn single_generic(arguments: &PathArguments) -> Option<&Type> {
    let PathArguments::AngleBracketed(arguments) = arguments else {
        return None;
    };
    if arguments.args.len() != 1 {
        return None;
    }
    match arguments.args.first()? {
        GenericArgument::Type(ty) => Some(ty),
        _ => None,
    }
}

/// Generic arguments of `path`, ignoring anything that is not a type.
pub(crate) fn generic_types(path: &syn::Path) -> Vec<&Type> {
    match path.segments.last().map(|segment| &segment.arguments) {
        Some(PathArguments::AngleBracketed(arguments)) => arguments
            .args
            .iter()
            .filter_map(|argument| match argument {
                GenericArgument::Type(ty) => Some(ty),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn unwrap_groups(mut ty: &Type) -> &Type {
    loop {
        match ty {
            Type::Group(group) => ty = &group.elem,
            Type::Paren(paren) => ty = &paren.elem,
            _ => return ty,
        }
    }
}

fn split(path: &str) -> Vec<String> {
    path.split("::").map(str::to_owned).collect()
}

pub(crate) fn display_type(ty: &Type) -> String {
    tokens_to_string(ty)
}

fn tokens_to_string(value: &impl quote::ToTokens) -> String {
    let mut text = value.to_token_stream().to_string();
    for (from, to) in [
        (" :: ", "::"),
        (":: ", "::"),
        (" < ", "<"),
        (" >", ">"),
        (" ,", ","),
        ("& ", "&"),
    ] {
        text = text.replace(from, to);
    }
    text
}

/// The last segment of every path in a key: `dyn OrderRepository`.
pub(crate) fn short_name(key: &str) -> String {
    let mut result = String::new();
    let mut segment = String::new();
    let mut characters = key.chars().peekable();
    while let Some(character) = characters.next() {
        if character == ':' && characters.peek() == Some(&':') {
            characters.next();
            segment.clear();
        } else if character.is_alphanumeric() || character == '_' {
            segment.push(character);
        } else {
            result.push_str(&segment);
            segment.clear();
            result.push(character);
        }
    }
    result.push_str(&segment);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(module: &[&str], source: &str) -> SourceFile {
        SourceFile {
            module_path: module.iter().map(|segment| (*segment).to_owned()).collect(),
            source_label: "src/test.rs".to_owned(),
            syntax: syn::parse_file(source).unwrap(),
        }
    }

    fn key(files: &[SourceFile], module: &str, ty: &str) -> String {
        let scopes = scopes(files);
        Resolver::new(&scopes, BTreeMap::new())
            .type_key(module, &syn::parse_str(ty).unwrap())
            .unwrap()
    }

    #[test]
    fn imports_re_exports_and_qualified_paths_lead_to_one_identity() {
        let files = [
            file(&["orders", "store"], "pub struct Store;"),
            file(&["orders"], "pub use self::store::Store; pub mod store {}"),
            file(&["a"], "use crate::orders::Store;"),
            file(&["b"], "use crate::orders::store as inner;"),
            file(&["c"], "use super::orders::*;"),
        ];
        let expected = "crate::orders::store::Store";
        assert_eq!(key(&files, "crate::a", "Store"), expected);
        assert_eq!(key(&files, "crate::b", "inner::Store"), expected);
        assert_eq!(key(&files, "crate::c", "Store"), expected);
        assert_eq!(key(&files, "crate::d", "crate::orders::Store"), expected);
    }

    #[test]
    fn external_types_generics_and_aliases_are_absolute() {
        let files = [file(
            &["app"],
            "use reqwest::Client; use scafra::prelude::*; pub struct User; pub type Http = Client;",
        )];
        assert_eq!(key(&files, "crate::app", "Client"), "::reqwest::Client");
        assert_eq!(key(&files, "crate::app", "Http"), "::reqwest::Client");
        assert_eq!(
            key(&files, "crate::app", "Vec<Option<User>>"),
            "Vec<Option<crate::app::User>>"
        );
        assert_eq!(
            key(&files, "crate::app", "PgPool"),
            "::scafra::data::DefaultPool"
        );
        assert_eq!(
            key(&files, "crate::app", "sqlx::PgPool"),
            "::scafra::data::DefaultPool"
        );
    }

    #[test]
    fn short_names_keep_the_shape_of_a_type() {
        assert_eq!(short_name("dyn crate::a::Repo"), "dyn Repo");
        assert_eq!(short_name("::x::Cache<crate::User, u8>"), "Cache<User, u8>");
    }
}
