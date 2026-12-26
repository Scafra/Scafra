//! Writes the functions that construct the application.

use std::fmt::Write as _;

use scafra_plan::GraphNodeKind;

use crate::{
    model::{GraphDependency, GraphModel, GraphNode, Mode},
    renderer::{borrow_resource, is_hook, line, stored_type},
};

const PRIVATE: &str = "::scafra::core::__private";

pub(crate) fn render_compose_functions(model: &GraphModel, output: &mut String) {
    const RESULT: &str = "Result<Graph, ::scafra::core::GraphError>";
    if !model.nodes.iter().any(starts_asynchronously) {
        line!(
            output,
            "\n    pub fn compose() -> {RESULT} {{ compose_with(Overrides::default()) }}\n"
        );
        line!(output, "    pub fn compose_with(overrides: Overrides) -> {RESULT} {{ compose_inner(&::scafra::__private::GraphContext::default(), overrides) }}\n");
        render_compose(model, false, output);
    }
    line!(output, "    pub async fn compose_async() -> {RESULT} {{ compose_async_with(Overrides::default()).await }}\n");
    line!(output, "    pub async fn compose_async_with(overrides: Overrides) -> {RESULT} {{ compose_async_with_policy(overrides, ::scafra::ShutdownPolicy::default()).await }}\n");
    line!(output, "    pub async fn compose_async_with_policy(overrides: Overrides, policy: ::scafra::ShutdownPolicy) -> {RESULT} {{ compose_async_in(&::scafra::__private::GraphContext::default(), overrides, policy).await }}\n");
    render_compose(model, true, output);
}

/// The configuration check must know the keys that select components.
pub(crate) fn render_condition_keys(model: &GraphModel, output: &mut String) {
    let keys = model
        .nodes
        .iter()
        .filter_map(|node| node.options.when.as_ref())
        .map(|condition| {
            condition
                .key
                .rsplit_once('.')
                .unwrap_or(("", &condition.key))
        })
        .collect::<std::collections::BTreeSet<_>>();
    for (prefix, name) in keys {
        line!(
            output,
            "    ::scafra::config::__config_key!({prefix:?}, {name:?});"
        );
    }
}

fn starts_asynchronously(node: &GraphNode) -> bool {
    node.flags.asynchronous && !node.flags.lazy
}

/// Functions that receive their arguments later than startup.
pub(crate) fn is_sink(node: &GraphNode) -> bool {
    is_hook(node.kind)
        || matches!(
            node.kind,
            GraphNodeKind::Route | GraphNodeKind::Router | GraphNodeKind::TestArgument
        )
        || node.is_request_scoped()
}

/// Nodes whose dependencies are all constructed after the same number of
/// waits. Each group starts together.
fn stages(model: &GraphModel) -> Vec<Vec<usize>> {
    let mut stage = vec![0; model.nodes.len()];
    let mut result = Vec::<Vec<usize>>::new();
    for index in &model.order {
        stage[*index] = model.nodes[*index]
            .dependencies
            .iter()
            .flat_map(|dependency| &dependency.targets)
            .map(|target| {
                stage[*target] + usize::from(starts_asynchronously(&model.nodes[*target]))
            })
            .max()
            .unwrap_or(0);
        while result.len() <= stage[*index] {
            result.push(Vec::new());
        }
        result[stage[*index]].push(*index);
    }
    result
}

/// Nodes that a test replaces together, because they have the same type. The
/// first one holds the replacement.
pub(crate) fn replacement_leader(model: &GraphModel, index: usize) -> usize {
    let node = &model.nodes[index];
    model
        .nodes
        .iter()
        .position(|other| {
            !is_sink(other)
                && other.output_type == node.output_type
                && other.qualifier == node.qualifier
        })
        .unwrap_or(index)
}

fn is_conditional(model: &GraphModel, index: usize) -> bool {
    model.nodes[index].options.when.is_some()
}

/// Whether `target` is the one that `dependency` receives.
fn chosen(model: &GraphModel, dependency: &GraphDependency, target: usize) -> Option<String> {
    if is_conditional(model, target) {
        return Some(format!("on_{target}"));
    }
    if dependency.mode == Mode::Many {
        return None;
    }
    let others = dependency
        .targets
        .iter()
        .filter(|other| is_conditional(model, **other))
        .map(|other| format!("on_{other}"))
        .collect::<Vec<_>>();
    (!others.is_empty()).then(|| format!("!({})", others.join(" || ")))
}

fn needed_by(consumer: usize, dependency: &GraphDependency) -> String {
    let mut reason = format!("live_{consumer} && overrides.node_{consumer}.is_none()");
    if let Some(slot) = dependency.trait_slot {
        let _ = write!(reason, " && overrides.trait_{slot}.is_none()");
    }
    reason
}

fn render_conditions(model: &GraphModel, output: &mut String) {
    for (index, node) in model.nodes.iter().enumerate() {
        let Some(condition) = &node.options.when else {
            continue;
        };
        let leader = replacement_leader(model, index);
        let replaced = if is_sink(node) {
            String::new()
        } else if leader == index {
            format!("overrides.node_{index}.is_some() || ")
        } else {
            format!("overrides.node_{leader}.is_none() && ")
        };
        line!(
            output,
            "        let on_{index}: bool = {replaced}context.condition({:?}, {:?}, {});",
            condition.key,
            condition.expected,
            condition.negated
        );
    }
}

/// A provider is only constructed when something that is not replaced still
/// needs it. A test that replaces a repository never connects.
fn render_liveness(model: &GraphModel, output: &mut String) {
    for index in model.order.iter().rev() {
        let mut reasons = Vec::new();
        for (consumer, node) in model.nodes.iter().enumerate() {
            for dependency in &node.dependencies {
                if !dependency.targets.contains(index) {
                    continue;
                }
                let mut reason = needed_by(consumer, dependency);
                if let Some(chosen) = chosen(model, dependency, *index) {
                    reason = format!("{reason} && {chosen}");
                }
                let reason = format!("({reason})");
                if !reasons.contains(&reason) {
                    reasons.push(reason);
                }
            }
        }
        let node = &model.nodes[*index];
        let live = if node.kind == GraphNodeKind::TestArgument {
            // Only for the test that asks, so another one can replace all that
            // needs a database.
            format!(
                "overrides.wanted.contains::<{}, {}>()",
                node.output_type,
                test_qualifier(node)
            )
        } else if !reasons.is_empty() {
            reasons.join(" || ")
        } else if is_conditional(model, *index) {
            format!("on_{index}")
        } else {
            "true".to_owned()
        };
        line!(output, "        let live_{index}: bool = {live};");
    }
}

/// The configuration must leave one provider for each dependency.
fn render_choice_checks(model: &GraphModel, output: &mut String) {
    for (consumer, node) in model.nodes.iter().enumerate() {
        for dependency in &node.dependencies {
            let conditional = dependency
                .targets
                .iter()
                .filter(|target| is_conditional(model, **target))
                .collect::<Vec<_>>();
            if conditional.is_empty() || dependency.mode == Mode::Many {
                continue;
            }
            let choices = conditional
                .iter()
                .map(|target| {
                    let node = &model.nodes[**target];
                    let condition = node.options.when.as_ref().map(ToString::to_string);
                    format!(
                        "({:?}, {:?}, on_{target})",
                        node.provider,
                        condition.unwrap_or_default()
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            let optional =
                dependency.mode == Mode::Optional || conditional.len() < dependency.targets.len();
            line!(
                output,
                "        if {} {{ if let Err(error) = {PRIVATE}::check_choice({:?}, &[{choices}], {optional}) {{ return Err(::scafra::core::GraphError::provider_failure({:?}, ::scafra::core::GraphPhase::Construction, {:?}, error)); }} }}",
                needed_by(consumer, dependency),
                crate::types::short_name(&dependency.key),
                node.provider,
                node.source
            );
        }
    }
}

fn render_compose(model: &GraphModel, asynchronous: bool, output: &mut String) {
    if asynchronous {
        line!(output, "    pub async fn compose_async_in(context: &::scafra::__private::GraphContext, mut overrides: Overrides, policy: ::scafra::ShutdownPolicy) -> Result<Graph, ::scafra::core::GraphError> {{");
    } else {
        line!(output, "    fn compose_inner(context: &::scafra::__private::GraphContext, mut overrides: Overrides) -> Result<Graph, ::scafra::core::GraphError> {{");
    }
    line!(output, "        let _plan = descriptor().plan()?;");
    render_conditions(model, output);
    render_liveness(model, output);
    render_choice_checks(model, output);

    let mut constructed = Vec::new();
    for stage in stages(model) {
        let (waiting, direct) = stage
            .into_iter()
            .partition::<Vec<_>, _>(|index| starts_asynchronously(&model.nodes[*index]));
        for index in direct {
            render_direct(model, index, asynchronous, &constructed, output);
            constructed.push(index);
        }
        if !waiting.is_empty() {
            render_waiting(model, &waiting, &constructed, output);
            constructed.extend(waiting);
        }
    }

    render_offers(model, output);
    line!(output, "        Ok(Graph {{");
    for (index, node) in model.nodes.iter().enumerate() {
        if node.kind == GraphNodeKind::TestArgument {
            continue;
        } else if is_hook(node.kind) {
            line!(output, "            hook_{index}: node_{index},");
        } else if node.flags.managed {
            line!(output, "            managed_{index}: node_{index},");
        } else if !model.has_consumers(index) {
            if is_conditional(model, index) {
                line!(output, "            node_{index},");
            } else {
                line!(
                    output,
                    "            node_{index}: {PRIVATE}::taken(&mut node_{index}),"
                );
            }
        }
    }
    line!(output, "        }})\n    }}\n");
}

/// What only the tests of the application receive.
fn render_offers(model: &GraphModel, output: &mut String) {
    for (index, node) in model.nodes.iter().enumerate() {
        if node.kind == GraphNodeKind::TestArgument {
            line!(
                output,
                "        if let Some(value) = node_{index} {{ ::scafra::__private::offer::<{}, {}>(context, value); }}",
                node.output_type,
                test_qualifier(node)
            );
        }
    }
}

fn test_qualifier(node: &GraphNode) -> &str {
    node.dependencies
        .first()
        .and_then(|dependency| dependency.qualifier.as_deref())
        .unwrap_or("()")
}

fn arguments(model: &GraphModel, node: &GraphNode) -> Vec<String> {
    let mut arguments = node
        .dependencies
        .iter()
        .map(|dependency| argument(model, dependency))
        .collect::<Vec<_>>();
    if node.flags.context {
        arguments.insert(0, "context".to_owned());
    }
    arguments
}

fn tuple(values: &[String]) -> String {
    let values = values
        .iter()
        .map(|value| format!("{value}, "))
        .collect::<String>();
    format!("({})", values.trim_end())
}

/// Turns the result of a provider into the value in the graph.
fn stored(model: &GraphModel, index: usize) -> &'static str {
    if model.is_shared(index) && !model.nodes[index].flags.returns_arc {
        "::std::sync::Arc::new(value)"
    } else {
        "value"
    }
}

fn render_direct(
    model: &GraphModel,
    index: usize,
    asynchronous: bool,
    constructed: &[usize],
    output: &mut String,
) {
    let node = &model.nodes[index];
    let arguments = arguments(model, node);
    line!(output, "        // {} [{}]", node.output, node.source);
    line!(
        output,
        "        let mut node_{index}: Option<{}> = if !live_{index} {{ None }} else if let Some(value) = overrides.node_{index}.take() {{ Some(value) }} else {{",
        stored_type(model, index)
    );
    if is_sink(node) {
        line!(output, "            Some({})", tuple(&arguments));
    } else if node.flags.lazy {
        render_lazy(node, &arguments, output);
    } else {
        let call = format!("{}({})", node.provider_expression, arguments.join(", "));
        line!(
            output,
            "            let started = ::std::time::Instant::now();"
        );
        if node.flags.fallible {
            line!(
                output,
                "            let value: {} = match {call} {{\n                Ok(value) => value,\n                Err(error) => {{",
                constructed_type(node)
            );
            if asynchronous {
                line!(
                    output,
                    "                    let mut failures = vec![::scafra::core::ProviderFailure::new({:?}, ::scafra::core::GraphPhase::Construction, {:?}, error)];",
                    node.provider, node.source
                );
                render_abort(model, constructed, output);
            } else {
                line!(
                    output,
                    "                    return Err(::scafra::core::GraphError::provider_failure({:?}, ::scafra::core::GraphPhase::Construction, {:?}, error));",
                    node.provider, node.source
                );
            }
            line!(output, "                }}\n            }};");
        } else {
            line!(
                output,
                "            let value: {} = {call};",
                constructed_type(node)
            );
        }
        line!(
            output,
            "            context.constructed({:?}, started);",
            node.provider
        );
        line!(output, "            Some({})", stored(model, index));
    }
    line!(output, "        }};");
}

/// The provider runs when a consumer calls `Lazy::get`.
fn render_lazy(node: &GraphNode, arguments: &[String], output: &mut String) {
    let count = node.dependencies.len();
    let owned = arguments
        .iter()
        .skip(usize::from(node.flags.context))
        .cloned()
        .collect::<Vec<_>>();
    line!(output, "            let arguments = {};", tuple(&owned));
    line!(output, "            let context = context.clone();");
    line!(
        output,
        "            Some(::scafra::core::Lazy::new({:?}, move || {{ let arguments = arguments.clone(); let context = context.clone(); async move {{",
        node.provider
    );
    let mut call = (0..count)
        .map(|position| format!("arguments.{position}"))
        .collect::<Vec<_>>();
    if node.flags.context {
        call.insert(0, "&context".to_owned());
    }
    let awaited = if node.flags.asynchronous {
        ".await"
    } else {
        ""
    };
    line!(
        output,
        "                let value = {}({}){awaited};",
        node.provider_expression,
        call.join(", ")
    );
    if node.flags.fallible {
        line!(output, "                let value = value.map_err(|error| ::scafra::core::BoxError::from(error))?;");
    }
    let value = if node.flags.returns_arc {
        "value"
    } else {
        "::std::sync::Arc::new(value)"
    };
    line!(
        output,
        "                Ok::<::std::sync::Arc<{}>, ::scafra::core::BoxError>({value})\n            }} }}))",
        node.output_type
    );
}

/// Starts several providers together. All of them finish, so that a failure
/// in one does not leave another half constructed.
fn render_waiting(
    model: &GraphModel,
    waiting: &[usize],
    constructed: &[usize],
    output: &mut String,
) {
    let names = waiting
        .iter()
        .map(|index| {
            format!(
                "{} [{}]",
                model.nodes[*index].output, model.nodes[*index].source
            )
        })
        .collect::<Vec<_>>();
    line!(output, "        // started together: {}", names.join(", "));
    // Each provider is on the heap. Otherwise the start of a large application
    // needs more stack than a thread has, because every level above has a copy.
    let mut future = String::new();
    let mut pattern = String::new();
    for index in waiting.iter().rev() {
        let node = &model.nodes[*index];
        let arguments = arguments(model, node);
        line!(
            output,
            "        let arguments_{index} = if live_{index} && overrides.node_{index}.is_none() {{ Some({}) }} else {{ None }};",
            tuple(&arguments)
        );
        let names = (0..arguments.len())
            .map(|position| format!("argument_{position}"))
            .collect::<Vec<_>>();
        let start = format!(
            "async move {{ match arguments_{index} {{ Some({}) => Some(::std::boxed::Box::pin(context.construct({:?}, {}({}))).await), None => None }} }}",
            tuple(&names),
            node.provider,
            node.provider_expression,
            names.join(", ")
        );
        if future.is_empty() {
            future = start;
            pattern = format!("result_{index}");
        } else {
            future = format!("{PRIVATE}::join({start}, {future})");
            pattern = format!("(result_{index}, {pattern})");
        }
    }
    line!(output, "        let {pattern} = {future}.await;");
    line!(
        output,
        "        let mut failures = Vec::<::scafra::core::ProviderFailure>::new();"
    );
    for index in waiting {
        let node = &model.nodes[*index];
        line!(
            output,
            "        let mut node_{index}: Option<{}> = match result_{index} {{",
            stored_type(model, *index)
        );
        if node.flags.fallible {
            line!(
                output,
                "            Some(Ok(value)) => {{ let value: {} = value; Some({}) }}",
                constructed_type(node),
                stored(model, *index)
            );
            line!(
                output,
                "            Some(Err(error)) => {{ failures.push(::scafra::core::ProviderFailure::new({:?}, ::scafra::core::GraphPhase::Construction, {:?}, error)); None }}",
                node.provider, node.source
            );
        } else {
            line!(
                output,
                "            Some(value) => {{ let value: {} = value; Some({}) }}",
                constructed_type(node),
                stored(model, *index)
            );
        }
        line!(
            output,
            "            None => overrides.node_{index}.take(),\n        }};"
        );
    }
    if waiting
        .iter()
        .any(|index| model.nodes[*index].flags.fallible)
    {
        let constructed = constructed
            .iter()
            .chain(waiting)
            .copied()
            .collect::<Vec<_>>();
        line!(output, "        if !failures.is_empty() {{");
        render_abort(model, &constructed, output);
        line!(output, "        }}");
    }
}

/// Closes what is constructed, in the reverse order, and returns the errors.
fn render_abort(model: &GraphModel, constructed: &[usize], output: &mut String) {
    line!(
        output,
        "                    let original = failures.remove(0);"
    );
    for prior in constructed.iter().rev() {
        let node = &model.nodes[*prior];
        if !node.flags.managed || node.flags.lazy {
            continue;
        }
        let target = borrow_resource(model, *prior);
        line!(
            output,
            "                    if let Some(resource) = &node_{prior} {{"
        );
        line!(output, "                        ::scafra::core::AsyncResource::request_shutdown({target}, ::scafra::ShutdownReason::StartupFailure);");
        line!(
            output,
            "                        if let Err(error) = ::scafra::core::AsyncResource::shutdown({target}, ::scafra::ShutdownReason::StartupFailure, policy).await {{ failures.push(::scafra::core::ProviderFailure::cleanup_failure({:?}, {:?}, error)); }}",
            node.provider, node.source
        );
        line!(output, "                    }}");
    }
    line!(output, "                    return Err(::scafra::core::GraphError::startup_failure(original, failures));");
}

/// The type returned by the provider, before the graph decides to share it.
fn constructed_type(node: &GraphNode) -> String {
    if node.flags.returns_arc {
        format!("::std::sync::Arc<{}>", node.output_type)
    } else {
        node.output_type.clone()
    }
}

/// The value of one provider for one dependency.
fn value(model: &GraphModel, dependency: &GraphDependency, index: usize) -> String {
    let node = &model.nodes[index];
    let live = format!("{PRIVATE}::live(&node_{index})");
    if dependency.shared && dependency.key.starts_with("dyn ") {
        format!(
            "{{ let value: ::std::sync::Arc<{}> = {live}.clone(); value }}",
            dependency.key
        )
    } else if dependency.shared || node.flags.lazy {
        format!("{live}.clone()")
    } else if model.is_shared(index) {
        format!("(**{live}).clone()")
    } else if node.flags.managed || (node.flags.clone && owned_consumers(model, index) > 1) {
        format!("{live}.clone()")
    } else {
        format!("{PRIVATE}::taken(&mut node_{index})")
    }
}

fn argument(model: &GraphModel, dependency: &GraphDependency) -> String {
    if dependency.mode == Mode::Many {
        let mut list = format!(
            "{{ let mut list = ::std::vec::Vec::<::std::sync::Arc<{}>>::new(); ",
            dependency.key
        );
        for target in &dependency.targets {
            let condition = if is_conditional(model, *target) {
                format!("if on_{target} ")
            } else {
                String::new()
            };
            let _ = write!(
                list,
                "{condition}{{ list.push({}); }} ",
                value(model, dependency, *target)
            );
        }
        list.push_str("list }");
        return list;
    }
    let optional = dependency.mode == Mode::Optional;
    let wrap = |value: String| {
        if optional {
            format!("Some({value})")
        } else {
            value
        }
    };
    let mut choice = String::new();
    let mut last = optional.then(|| "None".to_owned());
    for (position, target) in dependency.targets.iter().enumerate() {
        let value = wrap(value(model, dependency, *target));
        let must_be_this = !is_conditional(model, *target)
            || (!optional && position + 1 == dependency.targets.len());
        if must_be_this {
            last = Some(value);
        } else {
            let _ = write!(choice, "if on_{target} {{ {value} }} else ");
        }
    }
    let last = last.unwrap_or_else(|| "compile_error!(\"unlinked Scafra dependency\")".to_owned());
    let choice = if choice.is_empty() {
        last
    } else {
        format!("{choice}{{ {last} }}")
    };
    match dependency.trait_slot {
        Some(slot) => {
            let replaced = wrap("value.clone()".to_owned());
            format!("match &overrides.trait_{slot} {{ Some(value) => {replaced}, None => {{ {choice} }} }}")
        }
        None => choice,
    }
}

fn owned_consumers(model: &GraphModel, index: usize) -> usize {
    model
        .consumers(index)
        .filter(|dependency| !dependency.shared)
        .count()
}
