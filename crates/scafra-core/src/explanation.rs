//! The reasons behind a generated graph.

use crate::GraphNodeKind;

/// Which providers the generator chose, and why.
#[derive(Debug, Clone, Copy)]
pub struct GraphExplanation {
    /// Every component, in the order in which they are created.
    pub components: &'static [ComponentExplanation],
    /// Providers that are not in the program, with the reason.
    pub left_out: &'static [(&'static str, &'static str)],
    /// Modules with `scafra::boundary!()`.
    pub modules: &'static [ModuleExplanation],
}

/// A module with a public side, and the other modules it uses.
#[derive(Debug, Clone, Copy)]
pub struct ModuleExplanation {
    /// The name of the module.
    pub name: &'static str,
    /// Where it is written.
    pub source: &'static str,
    /// Name of the other module, and one place that uses it.
    pub uses: &'static [(&'static str, &'static str)],
}

impl GraphExplanation {
    /// Modules that need each other in a circle, for example
    /// `["orders", "billing", "orders"]`.
    pub fn module_cycle(&self) -> Option<Vec<&'static str>> {
        fn visit(
            modules: &[ModuleExplanation],
            name: &'static str,
            path: &mut Vec<&'static str>,
            finished: &mut Vec<&'static str>,
        ) -> Option<Vec<&'static str>> {
            if let Some(start) = path.iter().position(|visited| *visited == name) {
                let mut cycle = path[start..].to_vec();
                cycle.push(name);
                return Some(cycle);
            }
            if finished.contains(&name) {
                return None;
            }
            path.push(name);
            let uses = modules
                .iter()
                .find(|module| module.name == name)
                .map_or(&[] as &[_], |module| module.uses);
            for (used, _) in uses {
                if let Some(cycle) = visit(modules, used, path, finished) {
                    return Some(cycle);
                }
            }
            path.pop();
            finished.push(name);
            None
        }
        let mut finished = Vec::new();
        self.modules
            .iter()
            .find_map(|module| visit(self.modules, module.name, &mut Vec::new(), &mut finished))
    }
}

/// One component and why it is there.
#[derive(Debug, Clone, Copy)]
pub struct ComponentExplanation {
    /// The type that others ask for.
    pub output: &'static str,
    /// What kind of component it is.
    pub kind: GraphNodeKind,
    /// The function or the struct that makes it.
    pub provider: &'static str,
    /// Where that is written.
    pub source: &'static str,
    /// `singleton`, `transient` or `request`.
    pub scope: &'static str,
    /// Whether another component of the same type takes its place.
    pub is_default: bool,
    /// Present when the configuration decides whether it is used.
    pub condition: Option<ConditionExplanation>,
    /// What it needs.
    pub dependencies: &'static [DependencyExplanation],
}

/// A `when = "..."` on a component.
#[derive(Debug, Clone, Copy)]
pub struct ConditionExplanation {
    /// As it is written.
    pub text: &'static str,
    /// The key in the configuration.
    pub key: &'static str,
    /// The value that it must have. `None` is for `true`.
    pub expected: Option<&'static str>,
    /// Whether the condition is turned around.
    pub negated: bool,
}

/// What a component needs, and who makes it.
#[derive(Debug, Clone, Copy)]
pub struct DependencyExplanation {
    /// The type as it is written.
    pub wanted: &'static str,
    /// The providers that were chosen.
    pub providers: &'static [&'static str],
    /// Why they were chosen.
    pub reason: &'static str,
}
