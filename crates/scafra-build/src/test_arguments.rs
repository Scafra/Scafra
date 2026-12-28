//! The components that `#[scafra::test]` functions take as arguments.
//!
//! They are in the graph of a test only. This keeps a component alive that
//! nothing else uses yet, so it can be tested before it has a route.

use std::{collections::BTreeMap, io, path::Path};

use scafra_plan::GraphNodeKind;
use syn::{Attribute, FnArg, Item, ItemFn, Type};

use crate::{
    discovery::{collect_module_files, collect_source_files},
    model::{GraphNode, NodeFlags, SourceFile},
    options::ComponentOptions,
    parser::{tuple_type, ParseContext, ParseOptions},
    types::{has_cfg_test, scopes, Resolver},
};

/// The question to the compiler, beside the conditions in the source.
pub(crate) const CONDITION: &str = "test";

/// The source with the modules that are only compiled for tests. These are
/// the same files the application is read from, `src/main/` included.
pub(crate) fn files(root_file: &Path, manifest_dir: &Path) -> io::Result<Vec<SourceFile>> {
    let mut files = Vec::new();
    collect_module_files(root_file, manifest_dir, true, &mut files)?;
    let source_root = manifest_dir.join("src").join("main");
    if source_root.exists() {
        collect_source_files(
            &source_root,
            &mut Vec::new(),
            manifest_dir,
            true,
            &mut files,
        )?;
    }
    for file in &mut files {
        remove_condition(&mut file.syntax.attrs);
        show_tests(&mut file.syntax.items);
    }
    Ok(files)
}

fn remove_condition(attributes: &mut Vec<Attribute>) {
    attributes.retain(|attribute| !has_cfg_test(std::slice::from_ref(attribute)));
}

fn show_tests(items: &mut [Item]) {
    for item in items {
        match item {
            Item::Mod(module) => {
                remove_condition(&mut module.attrs);
                if let Some((_, items)) = &mut module.content {
                    show_tests(items);
                }
            }
            Item::Fn(function) => remove_condition(&mut function.attrs),
            Item::Use(import) => remove_condition(&mut import.attrs),
            _ => {}
        }
    }
}

/// `app: TestApp` is not a component.
fn is_test_app(ty: &Type) -> bool {
    matches!(ty, Type::Path(path)
        if path.path.segments.last().is_some_and(|last| last.ident == "TestApp"))
}

/// The name of a parameter is unique in its function.
fn name_of(argument: &syn::PatType) -> String {
    match &*argument.pat {
        syn::Pat::Ident(name) => name.ident.to_string(),
        _ => "_".to_owned(),
    }
}

fn arguments(function: &ItemFn) -> Vec<&syn::PatType> {
    let is_test = function.attrs.iter().any(|attribute| {
        let mut path = attribute.path().segments.iter().rev();
        path.next().is_some_and(|last| last.ident == "test")
            && path.next().is_some_and(|parent| parent.ident == "scafra")
    });
    function
        .sig
        .inputs
        .iter()
        .filter_map(|argument| match argument {
            FnArg::Typed(argument) if is_test && !is_test_app(&argument.ty) => Some(argument),
            _ => None,
        })
        .collect()
}

/// Whether there is a reason to ask the compiler.
pub(crate) fn exist(files: &[SourceFile]) -> bool {
    scopes(files)
        .iter()
        .flat_map(|scope| scope.items)
        .any(|item| matches!(item, Item::Fn(function) if !arguments(function).is_empty()))
}

/// One node for each type that a test takes.
pub(crate) fn nodes(
    files: &[SourceFile],
    aliases: BTreeMap<String, String>,
) -> (Vec<GraphNode>, Vec<String>) {
    let scopes = scopes(files);
    let resolver = Resolver::new(&scopes, aliases);
    let context = ParseContext::new(&scopes, &resolver, ParseOptions::default());
    let mut nodes = BTreeMap::new();
    let mut errors = Vec::new();
    for scope in &scopes {
        for item in scope.items {
            let Item::Fn(function) = item else {
                continue;
            };
            let line = function.sig.ident.span().start().line;
            let source = format!("{}:{line}", scope.source_label);
            for argument in arguments(function) {
                match context.dependency(&argument.ty, &argument.attrs, &[], scope, &source) {
                    Err(error) => errors.push(error),
                    Ok(dependency) => {
                        let qualifier = dependency.qualifier.clone().unwrap_or_default();
                        let dependencies = vec![dependency];
                        let output_type = tuple_type(&dependencies);
                        let key = format!("test {output_type} {qualifier}");
                        nodes.entry(key.clone()).or_insert_with(|| GraphNode {
                            kind: GraphNodeKind::TestArgument,
                            provider: format!("{}::{}", scope.module, function.sig.ident),
                            output: format!("{}({}: ..)", function.sig.ident, name_of(argument)),
                            key,
                            output_type,
                            source: source.clone(),
                            dependencies,
                            provides: Vec::new(),
                            qualifier: None,
                            provider_expression: String::new(),
                            options: ComponentOptions::default(),
                            flags: NodeFlags::default(),
                            template: false,
                            implementations: Vec::new(),
                        });
                    }
                }
            }
        }
    }
    (nodes.into_values().collect(), errors)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    /// A test in a file below `src/main/`, which no `mod` line names, may
    /// take a component too.
    #[test]
    fn tests_below_src_main_take_components() {
        let root =
            std::env::temp_dir().join(format!("scafra-test-arguments-{}", std::process::id()));
        fs::create_dir_all(root.join("src/main/reports")).unwrap();
        fs::write(
            root.join("src/main.rs"),
            "#[scafra::main]\nasync fn main() {}\n",
        )
        .unwrap();
        fs::write(
            root.join("src/main/orders.rs"),
            "pub struct OrderReport;\n\n#[cfg(test)]\nmod tests {\n    #[scafra::test]\n    async fn report(report: Arc<OrderReport>) {}\n}\n",
        )
        .unwrap();
        fs::write(
            root.join("src/main/reports/mod.rs"),
            "#[cfg(test)]\nmod checks;\n",
        )
        .unwrap();
        fs::write(
            root.join("src/main/reports/checks.rs"),
            "#[scafra::test]\nasync fn check(report: Arc<super::super::orders::OrderReport>) {}\n",
        )
        .unwrap();

        let files = files(&root.join("src/main.rs"), &root).unwrap();
        let labels: Vec<_> = files
            .iter()
            .map(|file| file.source_label.as_str())
            .collect();
        assert_eq!(
            labels,
            [
                "src/main.rs",
                "src/main/orders.rs",
                "src/main/reports/mod.rs",
                "src/main/reports/checks.rs"
            ]
        );
        assert!(exist(&files));
        fs::remove_dir_all(root).unwrap();
    }
}
