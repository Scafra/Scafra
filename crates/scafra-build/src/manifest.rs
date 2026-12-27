//! Component lists exported by libraries.
//!
//! A procedural macro cannot look into another crate. A library therefore
//! exports its components as text in a `macro_rules!` macro, and the
//! application passes that text to the graph generator. The generated graph
//! still calls the library through ordinary Rust paths, so the compiler checks
//! every type.

use std::collections::BTreeMap;

use scafra_plan::GraphNodeKind;

use crate::{
    compat,
    model::{GraphDependency, GraphNode, NodeFlags, SourceFile},
    options::{ComponentOptions, ComponentScope, Condition},
    parser::{parse_nodes, ParseOptions},
    types::{scopes, short_name, Resolver},
};

const HEADER: &str = "scafra-module-2";

#[derive(Debug, Clone, Default)]
pub(crate) struct LibraryModule {
    pub(crate) aliases: Vec<(String, String)>,
    pub(crate) nodes: Vec<GraphNode>,
}

/// Writes the manifest of a library crate from its source files.
pub(crate) fn render_manifest(
    crate_name: &str,
    fits: &str,
    files: &[SourceFile],
) -> Result<String, Vec<String>> {
    let (nodes, errors) = parse_nodes(
        files,
        Default::default(),
        ParseOptions {
            skip_private: true,
            ..ParseOptions::default()
        },
    );
    if !errors.is_empty() {
        return Err(errors);
    }
    let unsupported = nodes
        .iter()
        .filter(|node| kind_name(node.kind).is_none())
        .map(|node| {
            crate::with_code("SCF0112", format!(
                "`{}` at {} cannot be exported from a library; expose a controller or a service instead",
                node.output, node.source
            ))
        })
        .collect::<Vec<_>>();
    if !unsupported.is_empty() {
        return Err(unsupported);
    }

    let external = |path: &str| make_external(crate_name, path);
    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
    let mut output = format!(
        "{HEADER}\nlibrary\t{crate_name}\t{version}\t{fits}\t{}\n",
        compat::SCAFRA
    );
    let scopes = scopes(files);
    for (alias, target) in Resolver::new(&scopes, Default::default()).re_exports() {
        output.push_str(&format!(
            "alias\t{}\t{}\n",
            external(&alias),
            external(&target)
        ));
    }
    for node in &nodes {
        output.push_str(&format!(
            "node\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            kind_name(node.kind).unwrap_or("bean"),
            external(&node.provider),
            external(&node.key),
            external(&node.provider_expression),
            render_flags(node),
            node.qualifier.as_deref().map(external).unwrap_or_default(),
            node.provides
                .iter()
                .map(|provided| external(provided))
                .collect::<Vec<_>>()
                .join("|"),
            format_args!("{crate_name}/{}", node.source),
        ));
        if node.options.order != 0 {
            output.push_str(&format!("order\t{}\n", node.options.order));
        }
        if let Some(condition) = &node.options.when {
            output.push_str(&format!("when\t{condition}\n"));
        }
        for (owner, implemented) in &node.implementations {
            output.push_str(&format!(
                "impl\t{}\t{}\n",
                external(owner),
                external(implemented)
            ));
        }
        for dependency in &node.dependencies {
            output.push_str(&format!(
                "dep\t{}\t{}\t{}\n",
                external(&dependency.key),
                if dependency.shared { "shared" } else { "owned" },
                dependency
                    .qualifier
                    .as_deref()
                    .map(external)
                    .unwrap_or_default(),
            ));
        }
    }
    Ok(output)
}

pub(crate) fn parse_manifest(text: &str) -> Result<LibraryModule, String> {
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    if lines.next() != Some(HEADER) {
        return Err(crate::with_code(
            "SCF0112",
            "a Scafra module was built with an incompatible version of Scafra; use the same version for all crates",
        ));
    }
    let mut module = LibraryModule::default();
    for line in lines {
        // Hand-written manifests in the facade use ` ; ` for readability.
        let line = line.replace(" ; ", "\t");
        let fields = line.split('\t').map(str::trim).collect::<Vec<_>>();
        match fields.as_slice() {
            ["library", name, version, fits, built_with] => {
                compat::check_application(name, version, fits, built_with, compat::SCAFRA)?;
            }
            ["alias", alias, target] => module
                .aliases
                .push(((*alias).to_owned(), (*target).to_owned())),
            ["node", kind, provider, key, expression, flags, qualifier, provides, source] => {
                module.nodes.push(GraphNode {
                    kind: parse_kind(kind).ok_or_else(|| invalid(&line))?,
                    provider: (*provider).to_owned(),
                    output: short_name(key),
                    key: (*key).to_owned(),
                    output_type: (*key).to_owned(),
                    source: (*source).to_owned(),
                    dependencies: Vec::new(),
                    provides: provides
                        .split('|')
                        .filter(|value| !value.is_empty())
                        .map(str::to_owned)
                        .collect(),
                    qualifier: optional(qualifier),
                    provider_expression: (*expression).to_owned(),
                    options: parse_options(flags),
                    flags: parse_flags(flags),
                    template: key.contains('$'),
                    implementations: Vec::new(),
                });
            }
            ["order", order] => {
                let node = module.nodes.last_mut().ok_or_else(|| invalid(&line))?;
                node.options.order = order.parse().map_err(|_| invalid(&line))?;
            }
            ["when", condition] => {
                let node = module.nodes.last_mut().ok_or_else(|| invalid(&line))?;
                node.options.when = Some(Condition::parse(condition)?);
            }
            ["impl", owner, implemented] => {
                let node = module.nodes.last_mut().ok_or_else(|| invalid(&line))?;
                node.implementations
                    .push(((*owner).to_owned(), (*implemented).to_owned()));
            }
            ["dep", key, mode, rest @ ..] => {
                let node = module.nodes.last_mut().ok_or_else(|| invalid(&line))?;
                node.dependencies.push(GraphDependency::new(
                    *key,
                    *mode == "shared",
                    rest.first().and_then(|value| optional(value)),
                ));
            }
            _ => return Err(invalid(&line)),
        }
    }
    Ok(module)
}

/// Writes every type in a node by the path where it is declared.
pub(crate) fn follow_aliases(node: &mut GraphNode, aliases: &BTreeMap<String, String>) {
    let follow = |text: &mut String| *text = follow_in(text, aliases);
    follow(&mut node.key);
    follow(&mut node.output_type);
    node.qualifier.iter_mut().for_each(follow);
    node.provides.iter_mut().for_each(follow);
    for (owner, implemented) in &mut node.implementations {
        follow(owner);
        follow(implemented);
    }
    for dependency in &mut node.dependencies {
        follow(&mut dependency.key);
        dependency.qualifier.iter_mut().for_each(follow);
    }
}

/// Replaces whole paths, also inside generics.
fn follow_in(text: &str, aliases: &BTreeMap<String, String>) -> String {
    let is_path = |character: char| character.is_alphanumeric() || matches!(character, '_' | ':');
    let mut result = String::with_capacity(text.len());
    let mut rest = text;
    while !rest.is_empty() {
        let end = rest
            .find(|character| !is_path(character))
            .unwrap_or(rest.len());
        let (path, tail) = rest.split_at(end);
        result.push_str(aliases.get(path).map_or(path, String::as_str));
        let next = tail.find(is_path).unwrap_or(tail.len());
        result.push_str(&tail[..next]);
        rest = &tail[next..];
    }
    result
}

fn invalid(line: &str) -> String {
    format!("invalid Scafra module entry `{line}`")
}

fn optional(value: &str) -> Option<String> {
    (!value.is_empty() && value != "-").then(|| value.to_owned())
}

/// Replaces `crate` at the start of a path, also inside generics.
fn make_external(crate_name: &str, path: &str) -> String {
    let mut result = String::with_capacity(path.len() + crate_name.len());
    let mut rest = path;
    while let Some(position) = rest.find("crate::") {
        let boundary = rest[..position]
            .chars()
            .next_back()
            .is_none_or(|character| !(character.is_alphanumeric() || character == '_'));
        result.push_str(&rest[..position]);
        if boundary {
            result.push_str("::");
            result.push_str(crate_name);
            result.push_str("::");
        } else {
            result.push_str("crate::");
        }
        rest = &rest[position + "crate::".len()..];
    }
    result.push_str(rest);
    result
}

fn kind_name(kind: GraphNodeKind) -> Option<&'static str> {
    match kind {
        GraphNodeKind::Bean => Some("bean"),
        GraphNodeKind::Service => Some("service"),
        GraphNodeKind::Component => Some("component"),
        GraphNodeKind::Repository => Some("repository"),
        GraphNodeKind::Controller => Some("controller"),
        _ => None,
    }
}

fn parse_kind(name: &str) -> Option<GraphNodeKind> {
    [
        GraphNodeKind::Bean,
        GraphNodeKind::Service,
        GraphNodeKind::Component,
        GraphNodeKind::Repository,
        GraphNodeKind::Controller,
    ]
    .into_iter()
    .find(|kind| kind_name(*kind) == Some(name))
}

fn render_flags(node: &GraphNode) -> String {
    let (flags, options) = (node.flags, &node.options);
    [
        (flags.fallible, "fallible"),
        (flags.asynchronous, "async"),
        (options.default, "default"),
        (options.keep, "keep"),
        (options.scope == ComponentScope::Transient, "transient"),
        (options.scope == ComponentScope::Request, "request"),
        (flags.clone, "clone"),
        (flags.returns_arc, "arc"),
        (flags.managed, "managed"),
        (flags.context, "context"),
    ]
    .into_iter()
    .filter_map(|(set, name)| set.then_some(name))
    .collect::<Vec<_>>()
    .join(" ")
}

fn has(text: &str, name: &str) -> bool {
    text.split_whitespace().any(|flag| flag == name)
}

fn parse_flags(text: &str) -> NodeFlags {
    NodeFlags {
        fallible: has(text, "fallible"),
        asynchronous: has(text, "async"),
        clone: has(text, "clone"),
        returns_arc: has(text, "arc"),
        managed: has(text, "managed"),
        context: has(text, "context"),
        lazy: false,
    }
}

fn parse_options(text: &str) -> ComponentOptions {
    ComponentOptions {
        default: has(text, "default"),
        keep: has(text, "keep"),
        scope: if has(text, "transient") {
            ComponentScope::Transient
        } else if has(text, "request") {
            ComponentScope::Request
        } else {
            ComponentScope::Singleton
        },
        ..ComponentOptions::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn library_components_survive_the_text_format() {
        let files = [
            SourceFile {
                module_path: vec!["mail".to_owned()],
                source_label: "src/mail.rs".to_owned(),
                syntax: syn::parse_file(
                    "use std::sync::Arc; pub trait Mailer {} pub struct Smtp;
                     impl Mailer for Smtp {}
                     #[provides(default)] pub fn smtp() -> Smtp { Smtp }
                     #[service] pub struct Welcome { mailer: Arc<dyn Mailer> }",
                )
                .unwrap(),
            },
            SourceFile {
                module_path: Vec::new(),
                source_label: "src/lib.rs".to_owned(),
                syntax: syn::parse_file("pub mod mail; pub use mail::Mailer;").unwrap(),
            },
        ];
        let text = render_manifest("mail_kit", "2", &files).unwrap();
        let module = parse_manifest(&text).unwrap();
        assert_eq!(
            module.aliases,
            [(
                "::mail_kit::Mailer".to_owned(),
                "::mail_kit::mail::Mailer".to_owned()
            )]
        );
        let smtp = &module.nodes[0];
        assert_eq!(smtp.key, "::mail_kit::mail::Smtp");
        assert_eq!(smtp.provides, ["dyn ::mail_kit::mail::Mailer"]);
        assert!(smtp.options.default);
        assert!(module.nodes[1].dependencies[0].shared);
        assert_eq!(module.nodes[1].source, "mail_kit/src/mail.rs:4");
    }

    #[test]
    fn another_manifest_version_is_a_readable_error() {
        assert!(parse_manifest("scafra-module-9\n")
            .unwrap_err()
            .contains("same version for all crates"));
    }
}
