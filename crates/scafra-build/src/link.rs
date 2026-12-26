//! Connects every dependency to exactly one provider.

use std::collections::{BTreeMap, BTreeSet};

use scafra_plan::GraphNodeKind;

use crate::{
    generics::instantiate_templates,
    graph::graph_order,
    model::{GraphDependency, GraphEdge, GraphModel, GraphNode, Mode, NodeFlags, TraitSlot},
    options::{ComponentOptions, ComponentScope},
    parser::tuple_type,
    types::short_name,
};

/// Types that are loaded from the configuration, with what loads them.
const SETTINGS: [(&str, &str); 2] = [
    (
        "::scafra::config::Settings<",
        "::scafra::__private::load_settings",
    ),
    (
        "::scafra::config::LiveSettings<",
        "::scafra::__private::load_live",
    ),
];

pub(crate) fn link_graph(
    mut nodes: Vec<GraphNode>,
    application: bool,
) -> Result<GraphModel, Vec<String>> {
    let mut removed = Vec::new();
    read_modes(&mut nodes);
    instantiate_templates(&mut nodes, &mut removed)?;
    // Instances have their own dependencies.
    read_modes(&mut nodes);
    add_settings_providers(&mut nodes);
    remove_yielding_defaults(&mut nodes, &mut removed);
    remove_unused(&mut nodes, &mut removed, application);
    mark_lazy(&mut nodes)?;
    expand_transients(&mut nodes)?;
    for node in &mut nodes {
        if node.is_request_scoped() {
            node.output_type = tuple_type(&node.dependencies);
        }
    }

    assign_output_names(&mut nodes);
    nodes.sort_by(|left, right| {
        left.output
            .cmp(&right.output)
            .then_with(|| left.provider.cmp(&right.provider))
    });

    let mut errors = duplicate_outputs(&nodes);
    if !errors.is_empty() {
        return Err(errors);
    }

    let mut trait_slots = Vec::<TraitSlot>::new();
    let mut links = Vec::with_capacity(nodes.len());
    for node in &nodes {
        let mut node_links = Vec::with_capacity(node.dependencies.len());
        for dependency in &node.dependencies {
            let targets = match find_providers(&nodes, dependency) {
                Ok(targets) => targets,
                Err(problem) => {
                    errors.push(describe_problem(&nodes, node, dependency, problem));
                    Vec::new()
                }
            };
            for target in &targets {
                let provider = &nodes[*target];
                if provider.is_request_scoped() {
                    errors.push(crate::with_code("SCF0105", format!(
                        "`{}` at {} lives in one request and cannot be injected into `{}` at {}, which lives longer\n  help: take it as `Scoped<{0}>` in the route, and pass it to the method that needs it",
                        provider.output, provider.source, node.output, node.source
                    )));
                }
            }
            let one = matches!(dependency.mode, Mode::One | Mode::Optional);
            let trait_slot = (one && dependency.key.starts_with("dyn ")).then(|| {
                let slot = TraitSlot {
                    key: dependency.key.clone(),
                    qualifier: dependency.qualifier.clone(),
                };
                trait_slots
                    .iter()
                    .position(|existing| *existing == slot)
                    .unwrap_or_else(|| {
                        trait_slots.push(slot);
                        trait_slots.len() - 1
                    })
            });
            node_links.push((targets, trait_slot));
        }
        links.push(node_links);
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    for (node, links) in nodes.iter_mut().zip(links) {
        for (dependency, (targets, trait_slot)) in node.dependencies.iter_mut().zip(links) {
            dependency.targets = targets;
            dependency.trait_slot = trait_slot;
        }
    }

    let mut edges = Vec::new();
    for node in &nodes {
        for dependency in &node.dependencies {
            for target in &dependency.targets {
                let provider = &nodes[*target];
                let plain = !dependency.shared && dependency.mode == Mode::One;
                if plain && provider.flags.managed && !provider.flags.clone {
                    errors.push(crate::with_code("SCF0106", format!(
                        "Scafra async bean `{}` at {} must be injected as `Arc<{}>` by `{}` so the application retains ownership for shutdown",
                        provider.provider, provider.source, provider.output, node.output
                    )));
                }
                if plain && provider.flags.returns_arc {
                    errors.push(crate::with_code("SCF0106", format!(
                        "Scafra provider `{}` at {} returns `Arc<{}>`; `{}` at {} must inject it as `Arc<{}>`",
                        provider.provider, provider.source, provider.output, node.output, node.source, provider.output
                    )));
                }
                edges.push(GraphEdge {
                    consumer: node.output.clone(),
                    dependency: provider.output.clone(),
                    source: node.source.clone(),
                    // Cloned handles never compete for ownership.
                    shared: !plain || provider.flags.clone,
                });
            }
        }
    }
    edges.sort_by(|left, right| {
        left.consumer
            .cmp(&right.consumer)
            .then_with(|| left.dependency.cmp(&right.dependency))
            .then_with(|| left.source.cmp(&right.source))
    });
    if !errors.is_empty() {
        errors.sort();
        return Err(errors);
    }

    let names = nodes
        .iter()
        .map(|node| node.output.clone())
        .collect::<Vec<_>>();
    let order = graph_order(&names, &edges)?;
    Ok(GraphModel {
        nodes,
        edges,
        order,
        trait_slots,
        removed,
        modules: Vec::new(),
    })
}

/// `Vec<Arc<dyn Trait>>`, `Option<Arc<T>>` and `Lazy<T>` ask for the type
/// inside, unless the application provides exactly that type.
fn read_modes(nodes: &mut [GraphNode]) {
    let provided = nodes
        .iter()
        .map(|node| node.key.clone())
        .collect::<BTreeSet<_>>();
    for dependency in nodes.iter_mut().flat_map(|node| &mut node.dependencies) {
        if dependency.mode != Mode::One || dependency.shared || provided.contains(&dependency.key) {
            continue;
        }
        let inside = |outer: &str| {
            dependency
                .key
                .strip_prefix(outer)
                .and_then(|key| key.strip_suffix('>'))
        };
        let arc = |outer: &str| {
            inside(outer)
                .and_then(|key| key.strip_prefix("::std::sync::Arc<"))
                .and_then(|key| key.strip_suffix('>'))
        };
        let (key, mode) = if let Some(key) = arc("Vec<").filter(|key| key.starts_with("dyn ")) {
            (key.to_owned(), Mode::Many)
        } else if let Some(key) = arc("Option<") {
            (key.to_owned(), Mode::Optional)
        } else if let Some(key) = inside("::scafra::core::Lazy<") {
            (key.to_owned(), Mode::Lazy)
        } else {
            continue;
        };
        dependency.shared = mode != Mode::Lazy;
        dependency.key = key;
        dependency.mode = mode;
    }
}

/// A component that is injected as `Lazy<T>` anywhere is lazy everywhere.
fn mark_lazy(nodes: &mut [GraphNode]) -> Result<(), Vec<String>> {
    let mut errors = Vec::new();
    for index in 0..nodes.len() {
        let node = &nodes[index];
        let matching = |dependency: &&GraphDependency| {
            dependency.qualifier == node.qualifier
                && (dependency.key == node.key || node.provides.contains(&dependency.key))
        };
        let consumers = nodes
            .iter()
            .flat_map(|consumer| consumer.dependencies.iter().map(move |d| (consumer, d)))
            .filter(|(_, dependency)| matching(dependency))
            .collect::<Vec<_>>();
        if !consumers
            .iter()
            .any(|(_, dependency)| dependency.mode == Mode::Lazy)
        {
            continue;
        }
        if let Some((consumer, _)) = consumers
            .iter()
            .find(|(_, dependency)| dependency.mode != Mode::Lazy)
        {
            errors.push(crate::with_code("SCF0109", format!(
                "`{}` at {} is injected as `Lazy<{0}>` in one place and directly into `{}` at {}\n  help: use `Lazy<{0}>` in both, because a direct dependency is constructed at startup",
                node.output, node.source, consumer.output, consumer.source
            )));
        }
        if node.options.scope != ComponentScope::Singleton {
            errors.push(crate::with_code(
                "SCF0109",
                format!(
                    "`{}` at {} cannot be `Lazy`, because it has another scope",
                    node.output, node.source
                ),
            ));
        }
        nodes[index].flags.lazy = true;
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// Gives every consumer its own copy of a component with `scope = transient`.
/// The copies are told apart by a qualifier that cannot be written in source.
fn expand_transients(nodes: &mut Vec<GraphNode>) -> Result<(), Vec<String>> {
    let (templates, singletons) = std::mem::take(nodes)
        .into_iter()
        .partition::<Vec<_>, _>(|node| node.options.scope == ComponentScope::Transient);
    *nodes = singletons;
    let mut ancestors = vec![Vec::<String>::new(); nodes.len()];
    let mut copies = 0;
    let mut index = 0;
    while index < nodes.len() {
        for position in 0..nodes[index].dependencies.len() {
            let dependency = &nodes[index].dependencies[position];
            let Some(template) = templates.iter().find(|template| {
                template.qualifier == dependency.qualifier
                    && (template.key == dependency.key
                        || template.provides.contains(&dependency.key))
            }) else {
                continue;
            };
            if dependency.mode == Mode::Many || template.options.when.is_some() {
                return Err(vec![crate::with_code("SCF0109", format!(
                    "`{}` at {} has `scope = transient`, which cannot be combined with a list or a condition",
                    template.output, template.source
                ))]);
            }
            if ancestors[index].contains(&template.key) {
                return Err(vec![crate::with_code(
                    "SCF0104",
                    format!(
                        "Scafra graph contains a dependency cycle: `{}` at {} needs a new `{0}`",
                        template.output, template.source
                    ),
                )]);
            }
            copies += 1;
            let marker = format!("#{copies}");
            let mut copy = template.clone();
            copy.qualifier = Some(marker.clone());
            copy.output = format!("{} for {}", template.output, nodes[index].output);
            if nodes.iter().any(|node| node.output == copy.output) {
                copy.output = format!("{} {marker}", copy.output);
            }
            let mut path = ancestors[index].clone();
            path.push(template.key.clone());
            nodes[index].dependencies[position].qualifier = Some(marker);
            nodes.push(copy);
            ancestors.push(path);
        }
        index += 1;
    }
    Ok(())
}

/// Whether this node is loaded from the configuration.
pub(crate) fn is_settings(node: &GraphNode) -> bool {
    settings_provider(&node.key) == Some(node.provider_expression.as_str())
}

fn settings_provider(key: &str) -> Option<&'static str> {
    SETTINGS
        .iter()
        .find(|(prefix, _)| key.starts_with(prefix))
        .map(|(_, provider)| *provider)
}

/// `Settings<T>` and `LiveSettings<T>` never need a declaration: they are loaded from
/// configuration.
fn add_settings_providers(nodes: &mut Vec<GraphNode>) {
    let mut requested = BTreeMap::<String, String>::new();
    for node in nodes.iter() {
        for dependency in &node.dependencies {
            if settings_provider(&dependency.key).is_some() {
                requested
                    .entry(dependency.key.clone())
                    .or_insert_with(|| node.source.clone());
            }
        }
    }
    for (key, source) in requested {
        let Some(provider) = settings_provider(&key) else {
            continue;
        };
        if nodes.iter().any(|node| node.key == key) {
            continue;
        }
        let expression = crate::types::with_turbofish(&key);
        nodes.push(GraphNode {
            kind: GraphNodeKind::Bean,
            provider: format!("{expression}::load"),
            output: short_name(&key),
            output_type: key.clone(),
            source,
            dependencies: Vec::new(),
            provides: Vec::new(),
            qualifier: None,
            provider_expression: provider.to_owned(),
            options: ComponentOptions::default(),
            template: false,
            implementations: Vec::new(),
            flags: NodeFlags {
                fallible: true,
                clone: true,
                context: true,
                ..NodeFlags::default()
            },
            key,
        });
    }
}

fn same_binding(left: &GraphNode, right: &GraphNode) -> bool {
    left.key == right.key && left.qualifier == right.qualifier
}

/// A default yields to another component of the same type, or to one that
/// implements every trait that it is asked for as. Traits that nobody asks for,
/// such as `Debug`, do not make two components the same. It stays as the
/// fallback when only components with a condition can replace it.
fn remove_yielding_defaults(nodes: &mut Vec<GraphNode>, removed: &mut Vec<(String, String)>) {
    let mut index = 0;
    while index < nodes.len() {
        let node = &nodes[index];
        let is_asked = |key: &String| {
            nodes
                .iter()
                .flat_map(|consumer| &consumer.dependencies)
                .any(|dependency| dependency.key == *key)
        };
        let asked = node
            .provides
            .iter()
            .filter(|provided| is_asked(provided))
            .collect::<Vec<_>>();
        let only_as_trait = !asked.is_empty() && !is_asked(&node.key);
        let replacement = node
            .options
            .default
            .then(|| {
                nodes.iter().find(|other| {
                    !other.options.default
                        && other.options.when.is_none()
                        && (same_binding(node, other)
                            || (other.qualifier == node.qualifier
                                && only_as_trait
                                && asked.iter().all(|provided| {
                                    other.key == **provided || other.provides.contains(provided)
                                })))
                })
            })
            .flatten();
        if let Some(replacement) = replacement {
            removed.push((
                node.provider.clone(),
                format!(
                    "the default yields to `{}` at {}",
                    replacement.provider, replacement.source
                ),
            ));
            nodes.remove(index);
        } else {
            index += 1;
        }
    }
}

/// A default nobody asks for is not started. This is why selecting the
/// `postgres` feature does not open a connection by itself. In a program the
/// same goes for every component, except one that has to be closed: starting
/// it can be the purpose.
fn remove_unused(
    nodes: &mut Vec<GraphNode>,
    removed: &mut Vec<(String, String)>,
    application: bool,
) {
    loop {
        let unused = nodes.iter().position(|node| {
            let removable = matches!(
                node.kind,
                GraphNodeKind::Bean
                    | GraphNodeKind::Service
                    | GraphNodeKind::Component
                    | GraphNodeKind::Repository
            ) && !node.is_request_scoped()
                && !node.flags.managed;
            (node.options.default || (application && removable))
                && !node.options.keep
                && !nodes.iter().any(|consumer| {
                    consumer.dependencies.iter().any(|dependency| {
                        (dependency.qualifier == node.qualifier
                            || (dependency.mode == Mode::Many && dependency.qualifier.is_none()))
                            && (dependency.key == node.key
                                || node.provides.contains(&dependency.key))
                    })
                })
        });
        let Some(index) = unused else {
            return;
        };
        let node = nodes.remove(index);
        let name = match node.provider.strip_suffix("::new") {
            Some(name) => name.to_owned(),
            None => node.provider,
        };
        removed.push((name, "no component uses it".to_owned()));
    }
}

/// Uses the short type name when it is unique and the full path otherwise.
fn assign_output_names(nodes: &mut [GraphNode]) {
    let mut keys = BTreeMap::<String, BTreeSet<(String, Option<String>)>>::new();
    for node in nodes.iter() {
        keys.entry(node.output.clone())
            .or_default()
            .insert((node.key.clone(), node.qualifier.clone()));
    }
    for node in nodes.iter_mut() {
        if keys.get(&node.output).is_some_and(|keys| keys.len() > 1) {
            node.output = node.key.clone();
            if let Some(qualifier) = &node.qualifier {
                node.output = format!("{} @ {}", node.output, short_name(qualifier));
            }
        }
    }
    // Components with a condition can share a type; the configuration keeps one.
    let mut counts = BTreeMap::<String, usize>::new();
    for node in nodes.iter() {
        *counts.entry(node.output.clone()).or_default() += 1;
    }
    let conditional = nodes
        .iter()
        .filter(|node| node.options.when.is_some())
        .map(|node| node.output.clone())
        .collect::<BTreeSet<_>>();
    for node in nodes.iter_mut() {
        if counts.get(&node.output).is_some_and(|count| *count > 1)
            && conditional.contains(&node.output)
            && node.options.when.is_some()
        {
            node.output = format!("{} from {}", node.output, short_name(&node.provider));
        }
    }
}

fn duplicate_outputs(nodes: &[GraphNode]) -> Vec<String> {
    let mut errors = Vec::new();
    let mut providers = BTreeMap::<&str, &GraphNode>::new();
    for node in nodes {
        if let Some(first) = providers.insert(&node.output, node) {
            errors.push(crate::with_code("SCF0103", format!(
                "Scafra graph has duplicate output `{}` from `{}` at {} and `{}` at {}\n  help: remove one provider, mark one as `#[provides(default)]`, or separate them with `#[qualifier(...)]`",
                node.output, first.provider, first.source, node.provider, node.source
            )));
        }
    }
    errors
}

enum Problem {
    Missing,
    Ambiguous(Vec<usize>),
}

/// The providers of one dependency. With several, the configuration decides,
/// except for a list, which gets all of them.
fn find_providers(
    nodes: &[GraphNode],
    dependency: &GraphDependency,
) -> Result<Vec<usize>, Problem> {
    let provides =
        |node: &GraphNode| node.key == dependency.key || node.provides.contains(&dependency.key);
    if dependency.mode == Mode::Many {
        let mut targets = (0..nodes.len())
            .filter(|index| {
                let node = &nodes[*index];
                provides(node)
                    && (dependency.qualifier.is_none() || node.qualifier == dependency.qualifier)
            })
            .collect::<Vec<_>>();
        targets.sort_by_key(|index| (nodes[*index].options.order, nodes[*index].provider.clone()));
        return Ok(targets);
    }
    let candidates = |exact: bool| {
        (0..nodes.len())
            .filter(|index| {
                let node = &nodes[*index];
                node.qualifier == dependency.qualifier
                    && if exact {
                        node.key == dependency.key
                    } else {
                        provides(node)
                    }
            })
            .collect::<Vec<_>>()
    };
    let mut found = candidates(true);
    if found.is_empty() && dependency.key.starts_with("dyn ") {
        found = candidates(false);
    }
    let (conditional, always) = found
        .iter()
        .partition::<Vec<usize>, _>(|index| nodes[**index].options.when.is_some());
    match always.as_slice() {
        [] if conditional.is_empty() && dependency.mode == Mode::Optional => Ok(Vec::new()),
        [] if conditional.is_empty() => Err(Problem::Missing),
        [] => Ok(conditional),
        [only] if conditional.is_empty() || nodes[*only].options.default => {
            Ok(conditional.into_iter().chain([*only]).collect())
        }
        _ => Err(Problem::Ambiguous(found)),
    }
}

fn describe_problem(
    nodes: &[GraphNode],
    consumer: &GraphNode,
    dependency: &GraphDependency,
    problem: Problem,
) -> String {
    let name = short_name(&dependency.key);
    let qualified = dependency
        .qualifier
        .as_deref()
        .map(|qualifier| format!(" with `#[qualifier({})]`", short_name(qualifier)))
        .unwrap_or_default();
    match problem {
        Problem::Ambiguous(candidates) => {
            let candidates = candidates
                .into_iter()
                .map(|index| format!("`{}` at {}", nodes[index].output, nodes[index].source))
                .collect::<Vec<_>>()
                .join(", ");
            crate::with_code("SCF0102", format!(
                "Scafra graph has several implementations of `{name}` required by `{}` at {}: {candidates}\n  help: separate them with `#[qualifier(...)]`, choose one with `when = \"...\"` and mark the other as `default`, or inject all of them as `Vec<Arc<{name}>>`",
                consumer.output, consumer.source
            ))
        }
        Problem::Missing => {
            let mut message = format!(
                "Scafra graph is missing dependency `{name}`{qualified} required by `{}` at {}",
                consumer.output, consumer.source
            );
            let chain = consumer_chain(nodes, consumer);
            if chain.len() > 1 {
                message.push_str(&format!("\n  needed by: {}", chain.join(" <- ")));
            }
            message.push_str(&format!("\n  type: {}", dependency.key));
            let same_type = nodes
                .iter()
                .filter(|node| {
                    node.key == dependency.key || node.provides.contains(&dependency.key)
                })
                .map(|node| {
                    let qualifier = node
                        .qualifier
                        .as_deref()
                        .map(|qualifier| format!("with `#[qualifier({})]`", short_name(qualifier)))
                        .unwrap_or_else(|| "without a qualifier".to_owned());
                    format!("`{}` at {} {qualifier}", node.provider, node.source)
                })
                .collect::<Vec<_>>();
            let help = if !same_type.is_empty() {
                format!("the type is provided by {}", same_type.join(", "))
            } else if dependency.key.starts_with("dyn ") {
                format!(
                    "implement `{}` for a public `#[service]`, or return `Arc<{name}>` from a public `#[provides]` function",
                    name.trim_start_matches("dyn ")
                )
            } else if dependency.key.starts_with("::scafra::data::") {
                "select the `postgres`, `mysql` or `sqlite` feature of `scafra` in Cargo.toml"
                    .to_owned()
            } else if dependency.key.starts_with("crate") {
                format!("add `#[service]` to `{name}`, or return it from a public `#[provides]` function")
            } else {
                format!("return `{name}` from a public `#[provides]` function")
            };
            message.push_str(&format!("\n  help: {help}"));
            crate::with_code("SCF0101", message)
        }
    }
}

/// The path from the component with the problem up to something that needs it.
fn consumer_chain(nodes: &[GraphNode], start: &GraphNode) -> Vec<String> {
    let mut chain = vec![format!("`{}` ({})", start.output, start.source)];
    let mut current = start;
    let mut visited = BTreeSet::from([start.key.clone()]);
    while let Some(next) = nodes.iter().find(|node| {
        !visited.contains(&node.key)
            && node.dependencies.iter().any(|dependency| {
                dependency.key == current.key || current.provides.contains(&dependency.key)
            })
    }) {
        chain.push(format!("`{}` ({})", next.output, next.source));
        visited.insert(next.key.clone());
        current = next;
    }
    chain
}
