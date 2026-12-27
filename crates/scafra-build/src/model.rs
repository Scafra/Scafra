use std::{collections::BTreeMap, path::PathBuf};

use scafra_plan::GraphNodeKind;

use crate::options::ComponentOptions;

#[derive(Default)]
pub(crate) struct ModuleNode {
    pub(crate) files: BTreeMap<String, PathBuf>,
    pub(crate) children: BTreeMap<String, ModuleNode>,
}

pub(crate) struct SourceFile {
    pub(crate) module_path: Vec<String>,
    pub(crate) source_label: String,
    pub(crate) syntax: syn::File,
}

/// One provider in the graph.
#[derive(Debug, Clone)]
pub(crate) struct GraphNode {
    pub(crate) kind: GraphNodeKind,
    /// Readable provider name, for example `crate::orders::OrderService::new`.
    pub(crate) provider: String,
    /// Unique, readable output name used in diagnostics and descriptors.
    pub(crate) output: String,
    /// Canonical identity of the output type.
    pub(crate) key: String,
    /// Rust type of one constructed value.
    pub(crate) output_type: String,
    pub(crate) source: String,
    pub(crate) dependencies: Vec<GraphDependency>,
    /// Trait objects this value can be injected as.
    pub(crate) provides: Vec<String>,
    /// Canonical path of the marker type from `#[qualifier(...)]`.
    pub(crate) qualifier: Option<String>,
    pub(crate) provider_expression: String,
    pub(crate) options: ComponentOptions,
    pub(crate) flags: NodeFlags,
    /// Generic. The types contain `$T` until one is injected.
    pub(crate) template: bool,
    /// Which concrete types of a template implement which trait.
    pub(crate) implementations: Vec<(String, String)>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct NodeFlags {
    pub(crate) fallible: bool,
    pub(crate) asynchronous: bool,
    /// Owned consumers receive a clone, so there can be several.
    pub(crate) clone: bool,
    /// The provider itself returns `Arc<T>`.
    pub(crate) returns_arc: bool,
    /// Shut down through `AsyncResource`.
    pub(crate) managed: bool,
    /// The provider takes `&GraphContext` as its first argument.
    pub(crate) context: bool,
    /// Constructed when `Lazy<T>` is first used.
    pub(crate) lazy: bool,
}

/// What a consumer receives.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Mode {
    #[default]
    One,
    /// `Option<Arc<T>>`
    Optional,
    /// `Vec<Arc<dyn Trait>>`
    Many,
    /// `Lazy<T>`
    Lazy,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct GraphDependency {
    pub(crate) key: String,
    pub(crate) qualifier: Option<String>,
    pub(crate) shared: bool,
    pub(crate) mode: Mode,
    /// Filled when the graph is linked. More than one when the configuration
    /// decides, with the fallback last, or when all of them are injected.
    pub(crate) targets: Vec<usize>,
    /// Index in [`GraphModel::trait_slots`] when injected as a trait object.
    pub(crate) trait_slot: Option<usize>,
}

impl GraphDependency {
    pub(crate) fn new(key: impl Into<String>, shared: bool, qualifier: Option<String>) -> Self {
        Self {
            key: key.into(),
            qualifier,
            shared,
            ..Self::default()
        }
    }
}

/// A trait object that is injected somewhere and can be replaced in a test.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TraitSlot {
    pub(crate) key: String,
    pub(crate) qualifier: Option<String>,
}

pub(crate) struct GraphEdge {
    pub(crate) consumer: String,
    pub(crate) dependency: String,
    pub(crate) source: String,
    pub(crate) shared: bool,
}

pub(crate) struct GraphModel {
    pub(crate) nodes: Vec<GraphNode>,
    pub(crate) edges: Vec<GraphEdge>,
    pub(crate) order: Vec<usize>,
    pub(crate) trait_slots: Vec<TraitSlot>,
    /// Defaults that yielded or were never used, with the reason.
    pub(crate) removed: Vec<(String, String)>,
    /// Modules with a boundary.
    pub(crate) modules: Vec<crate::boundaries::Module>,
}

impl GraphNode {
    pub(crate) fn is_request_scoped(&self) -> bool {
        self.options.scope == crate::options::ComponentScope::Request
    }
}

impl GraphModel {
    /// The value is stored behind `Arc` because a consumer shares it.
    pub(crate) fn is_shared(&self, index: usize) -> bool {
        let node = &self.nodes[index];
        !node.flags.lazy
            && (node.flags.returns_arc || self.consumers(index).any(|dependency| dependency.shared))
    }

    pub(crate) fn has_consumers(&self, index: usize) -> bool {
        self.consumers(index).next().is_some()
    }

    pub(crate) fn consumers(&self, index: usize) -> impl Iterator<Item = &GraphDependency> {
        self.nodes
            .iter()
            .flat_map(|node| &node.dependencies)
            .filter(move |dependency| dependency.targets.contains(&index))
    }
}
