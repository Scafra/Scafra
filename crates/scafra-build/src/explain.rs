//! Describes the choices behind the graph, for `scafra explain`.

use crate::{
    model::{GraphDependency, GraphModel, Mode},
    options::ComponentScope,
    renderer::line,
    types::short_name,
};
use std::fmt::Write as _;

pub(crate) fn render_explanation(model: &GraphModel, output: &mut String) {
    line!(
        output,
        "    /// What was chosen, what was left out, and why."
    );
    line!(output, "    pub static EXPLANATION: ::scafra::core::GraphExplanation = ::scafra::core::GraphExplanation {{\n        components: &[");
    for node in &model.nodes {
        let scope = match node.options.scope {
            _ if node.flags.lazy => "singleton, created at first use",
            ComponentScope::Singleton => "singleton",
            ComponentScope::Transient => "transient",
            ComponentScope::Request => "request",
        };
        line!(
            output,
            "            ::scafra::core::ComponentExplanation {{ output: {:?}, kind: ::scafra::core::GraphNodeKind::{:?}, provider: {:?}, source: {:?}, scope: {scope:?}, is_default: {}, condition: {}, dependencies: &[",
            node.output,
            node.kind,
            node.provider,
            node.source,
            node.options.default,
            node.options.when.as_ref().map_or_else(
                || "None".to_owned(),
                |condition| format!(
                    "Some(::scafra::core::ConditionExplanation {{ text: {:?}, key: {:?}, expected: {:?}, negated: {} }})",
                    condition.to_string(),
                    condition.key,
                    condition.expected,
                    condition.negated
                )
            ),
        );
        for dependency in &node.dependencies {
            let providers = dependency
                .targets
                .iter()
                .map(|target| format!("{:?}", model.nodes[*target].output))
                .collect::<Vec<_>>()
                .join(", ");
            line!(
                output,
                "                ::scafra::core::DependencyExplanation {{ wanted: {:?}, providers: &[{providers}], reason: {:?} }},",
                wanted(dependency),
                reason(model, dependency)
            );
        }
        line!(output, "            ] }},");
    }
    line!(output, "        ],\n        left_out: &[");
    for (provider, reason) in &model.removed {
        line!(output, "            ({provider:?}, {reason:?}),");
    }
    line!(output, "        ],\n        modules: &[");
    for module in &model.modules {
        let uses = module
            .uses
            .iter()
            .map(|(name, source)| format!("({name:?}, {source:?})"))
            .collect::<Vec<_>>()
            .join(", ");
        line!(
            output,
            "            ::scafra::core::ModuleExplanation {{ name: {:?}, source: {:?}, uses: &[{uses}] }},",
            module.name,
            module.source
        );
    }
    line!(output, "        ],\n    }};\n");
}

fn wanted(dependency: &GraphDependency) -> String {
    let name = short_name(&dependency.key);
    let name = match dependency.mode {
        Mode::Many => format!("Vec<Arc<{name}>>"),
        Mode::Optional => format!("Option<Arc<{name}>>"),
        Mode::Lazy => format!("Lazy<{name}>"),
        Mode::One if dependency.shared => format!("Arc<{name}>"),
        Mode::One => name,
    };
    match dependency.qualifier.as_deref() {
        Some(qualifier) if !qualifier.starts_with('#') => {
            format!("{name} with the qualifier {}", short_name(qualifier))
        }
        _ => name,
    }
}

fn reason(model: &GraphModel, dependency: &GraphDependency) -> String {
    let conditions = dependency
        .targets
        .iter()
        .filter_map(|target| {
            let node = &model.nodes[*target];
            let condition = node.options.when.as_ref()?;
            Some(format!("{} when `{condition}`", node.output))
        })
        .collect::<Vec<_>>();
    if dependency.mode == Mode::Many {
        return match dependency.targets.len() {
            0 => "no component implements the trait".to_owned(),
            count => format!("all {count} components that implement the trait, by `order`"),
        };
    }
    let fallback = dependency
        .targets
        .iter()
        .map(|target| &model.nodes[*target])
        .find(|node| node.options.when.is_none());
    if !conditions.is_empty() {
        let otherwise = match fallback {
            Some(node) => format!(", and {} otherwise", node.output),
            None if dependency.mode == Mode::Optional => ", and nothing otherwise".to_owned(),
            None => String::new(),
        };
        return format!(
            "the configuration decides: {}{otherwise}",
            conditions.join(", ")
        );
    }
    let Some(node) = fallback else {
        return "no component provides it".to_owned();
    };
    if crate::link::is_settings(node) {
        "read from the configuration".to_owned()
    } else if node.options.default {
        "the default, because the application has no other".to_owned()
    } else if dependency.key.starts_with("dyn ") && node.key != dependency.key {
        "the only component that implements the trait".to_owned()
    } else if dependency
        .qualifier
        .as_deref()
        .is_some_and(|qualifier| !qualifier.starts_with('#'))
    {
        "the only provider with this qualifier".to_owned()
    } else {
        "the only provider of the type".to_owned()
    }
}
