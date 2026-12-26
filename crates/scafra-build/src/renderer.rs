//! Writes the typed graph as ordinary, readable Rust.

use std::fmt::Write as _;

use scafra_plan::GraphNodeKind;

use crate::{
    build_info::BuildInfo,
    compose::{is_sink, render_compose_functions, render_condition_keys, replacement_leader},
    explain::render_explanation,
    model::{GraphModel, GraphNode, ModuleNode},
};

/// Application-level choices that end up in the generated module.
#[derive(Debug, Clone, Default)]
pub(crate) struct RenderOptions {
    /// Generate `boot`, used by `#[scafra::main]` and `#[scafra::test]`.
    pub(crate) application: bool,
    pub(crate) worker: bool,
    pub(crate) manifest_dir: std::path::PathBuf,
    /// Path of `fn(Router) -> Router`, applied around the whole application.
    pub(crate) layer: Option<String>,
    /// Version, description and absolute path of each migration.
    pub(crate) migrations: Vec<(i64, String, String)>,
    /// Name and absolute path of each file in `static`.
    pub(crate) assets: Vec<(String, String)>,
}

macro_rules! line {
    ($output:expr, $($argument:tt)*) => {{
        // Writing to a String cannot fail.
        let _ = writeln!($output, $($argument)*);
    }};
}
pub(crate) use line;

#[cfg(test)]
pub(crate) fn render_graph(model: &GraphModel, output: &mut String) {
    render_graph_with(model, &RenderOptions::default(), output);
}

pub(crate) fn render_graph_with(model: &GraphModel, options: &RenderOptions, output: &mut String) {
    for (provider, reason) in &model.removed {
        line!(output, "// not used: {provider} ({reason})");
    }
    output.push_str(
        "\n#[allow(dead_code, unreachable_code, unused_mut, unused_variables, unused_parens, private_interfaces, clippy::all)]\npub mod __scafra_graph {\n",
    );
    render_descriptor(model, output);
    render_graph_struct(model, output);
    render_resource_set(model, output);
    render_routes(model, output);
    render_graph_impl(model, output);
    render_overrides(model, output);
    render_compose_functions(model, output);
    render_explanation(model, output);
    render_condition_keys(model, output);
    if options.application {
        render_application(model, options, output);
    }
    output.push_str("}\n");
}

fn render_descriptor(model: &GraphModel, output: &mut String) {
    line!(
        output,
        "    static NODES: &[::scafra::core::GraphNodeDescriptor] = &["
    );
    for node in &model.nodes {
        line!(
            output,
            "        ::scafra::core::GraphNodeDescriptor {{ provider: {:?}, output: {:?}, source: {:?}, kind: ::scafra::core::GraphNodeKind::{:?} }},",
            node.provider, node.output, node.source, node.kind
        );
    }
    line!(output, "    ];");
    line!(
        output,
        "    static EDGES: &[::scafra::core::GraphEdgeDescriptor] = &["
    );
    for edge in &model.edges {
        line!(
            output,
            "        ::scafra::core::GraphEdgeDescriptor {{ consumer: {:?}, dependency: {:?}, source: {:?} }},",
            edge.consumer, edge.dependency, edge.source
        );
    }
    line!(output, "    ];");
    line!(output, "    static DESCRIPTOR: ::scafra::core::GraphDescriptor = ::scafra::core::GraphDescriptor {{ nodes: NODES, edges: EDGES }};\n");
    line!(
        output,
        "    pub fn descriptor() -> &'static ::scafra::core::GraphDescriptor {{ &DESCRIPTOR }}\n"
    );
}

/// Resources in the order they are made. They are closed in reverse, so the
/// background tasks come last: what they use must still be open while they end.
fn managed(model: &GraphModel) -> Vec<usize> {
    let mut managed = model
        .order
        .iter()
        .copied()
        .filter(|index| model.nodes[*index].flags.managed)
        .collect::<Vec<_>>();
    managed.sort_by_key(|index| model.nodes[*index].key == "::scafra::tasks::Tasks");
    managed
}

pub(crate) fn is_hook(kind: GraphNodeKind) -> bool {
    matches!(
        kind,
        GraphNodeKind::StartHook
            | GraphNodeKind::ReadyHook
            | GraphNodeKind::ShutdownHook
            | GraphNodeKind::EventListener
            | GraphNodeKind::Handler
            | GraphNodeKind::SeedHook
            | GraphNodeKind::Main
    )
}

/// Functions of one kind in the order they run.
fn functions(model: &GraphModel, kind: GraphNodeKind) -> Vec<(usize, &GraphNode)> {
    let mut nodes = model
        .nodes
        .iter()
        .enumerate()
        .filter(|(_, node)| node.kind == kind)
        .collect::<Vec<_>>();
    nodes.sort_by(|left, right| {
        (left.1.options.order, &left.1.provider).cmp(&(right.1.options.order, &right.1.provider))
    });
    nodes
}

/// The listeners are known from here on, before any lifecycle function runs.
fn render_listeners(model: &GraphModel, context: &str, output: &mut String) {
    let listeners = if functions(model, GraphNodeKind::EventListener).is_empty()
        && functions(model, GraphNodeKind::Handler).is_empty()
    {
        "Vec::new()"
    } else {
        "graph.take_listeners()"
    };
    line!(output, "        {context}.set_listeners({listeners});");
}

/// The type of a value while it lives in the graph.
pub(crate) fn stored_type(model: &GraphModel, index: usize) -> String {
    let node = &model.nodes[index];
    if node.flags.lazy {
        format!("::scafra::core::Lazy<{}>", node.output_type)
    } else if model.is_shared(index) {
        format!("::std::sync::Arc<{}>", node.output_type)
    } else {
        node.output_type.clone()
    }
}

fn render_graph_struct(model: &GraphModel, output: &mut String) {
    line!(output, "    pub struct Graph {{");
    for (index, node) in model.nodes.iter().enumerate() {
        let ty = stored_type(model, index);
        if node.kind == GraphNodeKind::TestArgument {
            continue;
        } else if is_hook(node.kind) {
            line!(output, "        hook_{index}: Option<{ty}>,");
        } else if node.flags.managed {
            line!(output, "        managed_{index}: Option<{ty}>,");
        } else if !model.has_consumers(index) {
            let ty = if node.options.when.is_some() {
                format!("Option<{ty}>")
            } else {
                ty
            };
            line!(output, "        pub node_{index}: {ty},");
        }
    }
    line!(output, "    }}\n");
    line!(output, "    pub struct Resources {{");
    for index in managed(model) {
        line!(
            output,
            "        resource_{index}: Option<{}>,",
            stored_type(model, index)
        );
    }
    line!(output, "    }}\n");
}

/// Borrows the resource itself, whether or not it is stored behind `Arc`.
pub(crate) fn borrow_resource(model: &GraphModel, index: usize) -> &'static str {
    if model.is_shared(index) {
        "resource.as_ref()"
    } else {
        "resource"
    }
}

fn render_resource_set(model: &GraphModel, output: &mut String) {
    let managed = managed(model);
    line!(
        output,
        "    impl ::scafra::core::AsyncResourceSet for Resources {{"
    );
    line!(
        output,
        "        fn request_shutdown(&self, reason: ::scafra::ShutdownReason) {{"
    );
    for index in managed.iter().rev() {
        line!(
            output,
            "            if let Some(resource) = &self.resource_{index} {{ ::scafra::core::AsyncResource::request_shutdown({}, reason); }}",
            borrow_resource(model, *index)
        );
    }
    line!(output, "        }}\n");
    line!(output, "        async fn shutdown(&self, reason: ::scafra::ShutdownReason, policy: ::scafra::ShutdownPolicy) -> Result<(), ::scafra::core::GraphError> {{");
    line!(output, "            let mut failures = Vec::new();");
    for index in managed.iter().rev() {
        let node = &model.nodes[*index];
        let target = borrow_resource(model, *index);
        line!(
            output,
            "            if let Some(resource) = &self.resource_{index} {{"
        );
        line!(
            output,
            "                ::scafra::core::AsyncResource::request_shutdown({target}, reason);"
        );
        line!(
            output,
            "                if let Err(error) = ::scafra::core::AsyncResource::shutdown({target}, reason, policy).await {{ failures.push(::scafra::core::ProviderFailure::cleanup_failure({:?}, {:?}, error)); }}",
            node.provider, node.source
        );
        line!(output, "            }}");
    }
    line!(output, "            if failures.is_empty() {{ Ok(()) }} else {{ Err(::scafra::core::GraphError::shutdown_failure(failures)) }}");
    line!(output, "        }}\n    }}\n");
}

/// The name used by `stringify!` in the controller macros.
fn type_name(node: &GraphNode) -> &str {
    node.key.rsplit("::").next().unwrap_or(&node.key)
}

fn companion(node: &GraphNode, prefix: &str) -> String {
    match node.provider.rsplit_once("::") {
        Some((module, name)) => format!("{module}::{prefix}{name}"),
        None => format!("{prefix}{}", node.provider),
    }
}

fn render_graph_impl(model: &GraphModel, output: &mut String) {
    const ROUTER: &str = "::scafra::web::axum::Router";
    const ERROR: &str = "::scafra::web::WebError";
    let managed = managed(model);
    let controllers = model
        .nodes
        .iter()
        .enumerate()
        .filter(|(index, node)| {
            node.kind == GraphNodeKind::Controller && !model.has_consumers(*index)
        })
        .collect::<Vec<_>>();
    let composed = controllers
        .iter()
        .map(|(_, node)| format!("{:?}", type_name(node)))
        .collect::<Vec<_>>()
        .join(", ");

    line!(output, "    impl Graph {{");
    line!(output, "        ::scafra::__scafra_if_integrations! {{");
    if managed.is_empty() {
        line!(output, "        pub fn build_router(self, actuator: &::scafra::ActuatorConfig, security: &::scafra::SecurityConfig, request_timeout: Option<::std::time::Duration>) -> Result<{ROUTER}, {ERROR}> {{ self.build_router_and_resources(actuator, security, request_timeout).0 }}");
        line!(output, "        pub fn build_router_with_health_registry(self, actuator: &::scafra::ActuatorConfig, security: &::scafra::SecurityConfig, health_registry: ::scafra::HealthRegistry, request_timeout: Option<::std::time::Duration>) -> Result<{ROUTER}, {ERROR}> {{ self.build_router_with_health_registry_and_resources(actuator, security, health_registry, request_timeout).0 }}");
    }
    line!(output, "        pub fn build_router_and_resources(self, actuator: &::scafra::ActuatorConfig, security: &::scafra::SecurityConfig, request_timeout: Option<::std::time::Duration>) -> (Result<{ROUTER}, {ERROR}>, Resources) {{ self.build_router_with_options_and_resources(&::scafra::web::RouterOptions {{ actuator: actuator.clone(), security: security.clone(), request_timeout, ..Default::default() }}) }}");
    line!(output, "        pub fn build_router_with_health_registry_and_resources(self, actuator: &::scafra::ActuatorConfig, security: &::scafra::SecurityConfig, health_registry: ::scafra::HealthRegistry, request_timeout: Option<::std::time::Duration>) -> (Result<{ROUTER}, {ERROR}>, Resources) {{");
    line!(output, "            let options = ::scafra::web::RouterOptions {{ actuator: actuator.clone(), security: security.clone(), request_timeout, ..Default::default() }};");
    line!(output, "            match ::scafra::actuator::router_with_health_registry(actuator, health_registry) {{ Ok(router) => self.build_router_with_options_router_and_resources(router, &options), Err(error) => (Err(error.into()), self.into_resources()) }}");
    line!(output, "        }}\n        }}\n");

    line!(
        output,
        "        pub fn into_resources(self) -> Resources {{ Resources {{"
    );
    for index in &managed {
        line!(
            output,
            "            resource_{index}: self.managed_{index},"
        );
    }
    line!(output, "        }} }}\n");

    line!(
        output,
        "        /// Futures for lifecycle functions, in the order they run."
    );
    line!(
        output,
        "        pub fn take_hooks(&mut self) -> ::scafra::core::LifecycleHooks {{"
    );
    line!(
        output,
        "            let mut hooks = ::scafra::core::LifecycleHooks::default();"
    );
    for (kind, list) in [
        (GraphNodeKind::StartHook, "start"),
        (GraphNodeKind::ReadyHook, "ready"),
        (GraphNodeKind::ShutdownHook, "shutdown"),
        (GraphNodeKind::SeedHook, "seed"),
    ] {
        for (index, node) in functions(model, kind) {
            line!(
                output,
                "            if let Some(arguments) = self.hook_{index}.take() {{ hooks.{list}.push(({:?}, {}(arguments))); }}",
                node.provider,
                companion(node, "__scafra_hook_")
            );
        }
    }
    line!(output, "            hooks\n        }}\n");

    let listeners = functions(model, GraphNodeKind::EventListener);
    let handlers = functions(model, GraphNodeKind::Handler);
    if !(listeners.is_empty() && handlers.is_empty()) {
        line!(
            output,
            "        pub fn take_listeners(&mut self) -> Vec<::scafra::events::Listener> {{"
        );
        for (index, node) in handlers {
            line!(
                output,
                "            if let Some(arguments) = self.hook_{index}.take() {{ {}({:?}, arguments); }}",
                companion(node, "__scafra_handler_"),
                node.provider
            );
        }
        line!(
            output,
            "            #[allow(unused_mut)]\n            let mut listeners = Vec::new();"
        );
        for (index, node) in listeners {
            line!(
                output,
                "            if let Some(arguments) = self.hook_{index}.take() {{ listeners.push({}({:?}, arguments)); }}",
                companion(node, "__scafra_listener_"),
                node.provider
            );
        }
        line!(output, "            listeners\n        }}\n");
    }

    line!(output, "        ::scafra::__scafra_if_web! {{");
    if managed.is_empty() {
        line!(output, "        pub fn build_router_with_options(self, options: &::scafra::web::RouterOptions) -> Result<{ROUTER}, {ERROR}> {{ self.build_router_with_options_and_resources(options).0 }}");
    }
    line!(output, "        pub fn build_router_with_options_and_resources(self, options: &::scafra::web::RouterOptions) -> (Result<{ROUTER}, {ERROR}>, Resources) {{ match ::scafra::web::operational_router(options) {{ Ok(router) => self.build_router_with_options_router_and_resources(router, options), Err(error) => (Err(error), self.into_resources()) }} }}");
    line!(output, "        pub fn build_finalized_router_with_options_and_resources(self, options: &::scafra::web::RouterOptions) -> (Result<::scafra::web::FinalizedRouter, {ERROR}>, Resources) {{ match ::scafra::web::managed_operational_router(options) {{ Ok(router) => self.build_router_with_finalizer_and_resources(router, options, ::scafra::web::finish_managed_router, true), Err(error) => (Err(error), self.into_resources()) }} }}");
    line!(output, "        fn build_router_with_options_router_and_resources(self, router: {ROUTER}, options: &::scafra::web::RouterOptions) -> (Result<{ROUTER}, {ERROR}>, Resources) {{ self.build_router_with_finalizer_and_resources(router, options, ::scafra::web::finish_router_with_options, false) }}");
    line!(output, "        fn build_router_with_finalizer_and_resources<T, F>(self, mut router: {ROUTER}, options: &::scafra::web::RouterOptions, finalize: F, managed_defaults: bool) -> (Result<T, {ERROR}>, Resources) where F: FnOnce({ROUTER}, &[::scafra::web::RouteMetadata], &::scafra::web::RouterOptions) -> Result<T, {ERROR}> {{");
    line!(output, "            let resources = Resources {{");
    for index in &managed {
        line!(
            output,
            "                resource_{index}: self.managed_{index},"
        );
    }
    line!(output, "            }};");
    line!(
        output,
        "            let result = (|| -> Result<T, {ERROR}> {{"
    );
    line!(
        output,
        "            let composed_controllers: &[&str] = &[{composed}];"
    );
    line!(output, "            let routes = routes();");
    let functions = model
        .nodes
        .iter()
        .enumerate()
        .filter(|(_, node)| node.kind == GraphNodeKind::Route)
        .collect::<Vec<_>>();
    line!(
        output,
        "            ::scafra::web::validate_routes_with_options(&routes, options)?;"
    );
    line!(output, "            router = if managed_defaults {{ ::scafra::web::__private::register_default_controllers_with_options(router, composed_controllers, options)? }} else {{ ::scafra::web::register_default_controllers(router, composed_controllers) }};");
    for (index, node) in &controllers {
        line!(
            output,
            "            router = {}::__scafra_register_routes_with(router, self.node_{index});",
            node.output_type
        );
    }
    for (index, node) in &functions {
        line!(
            output,
            "            router = {}(router, self.node_{index});",
            companion(node, "__scafra_route_")
        );
    }
    for (index, node) in model.nodes.iter().enumerate() {
        if node.kind == GraphNodeKind::Router {
            line!(
                output,
                "            router = ::scafra::web::merge_axum_router(router, {}(self.node_{index}), {:?})?;",
                companion(node, "__scafra_router_"),
                node.provider
            );
        }
    }
    let scoped = model
        .nodes
        .iter()
        .enumerate()
        .filter(|(_, node)| node.is_request_scoped())
        .collect::<Vec<_>>();
    if !scoped.is_empty() {
        line!(
            output,
            "            let mut scopes = ::scafra::web::RequestScopes::default();"
        );
        for (index, node) in scoped {
            let companion = if node.kind == GraphNodeKind::Bean {
                companion(node, "__scafra_scope_")
            } else {
                format!("{}::__scafra_scope", node.key)
            };
            line!(
                output,
                "            scopes.add::<{}>({companion}(self.node_{index}));",
                node.key
            );
        }
        line!(output, "            router = scopes.install(router);");
    }
    line!(output, "            finalize(router, &routes, options)");
    line!(output, "            }})();");
    line!(output, "            (result, resources)");
    line!(output, "        }}\n        }}\n    }}\n");
}

/// The routes are known without constructing anything.
fn render_routes(model: &GraphModel, output: &mut String) {
    let controllers = model
        .nodes
        .iter()
        .enumerate()
        .filter(|(index, node)| {
            node.kind == GraphNodeKind::Controller && !model.has_consumers(*index)
        })
        .map(|(_, node)| node)
        .collect::<Vec<_>>();
    let composed = controllers
        .iter()
        .map(|node| format!("{:?}", type_name(node)))
        .collect::<Vec<_>>()
        .join(", ");
    line!(
        output,
        "    pub fn routes() -> Vec<::scafra::__private::Route> {{"
    );
    line!(output, "        let mut routes = Vec::new();");
    line!(output, "        ::scafra::__scafra_if_web! {{");
    line!(
        output,
        "        routes.extend(::scafra::web::default_controller_metadata(&[{composed}]));"
    );
    for node in &controllers {
        line!(
            output,
            "        routes.extend(<{} as ::scafra::web::ControllerRoutes>::route_metadata().iter().copied());",
            node.output_type
        );
    }
    for node in &model.nodes {
        if node.kind == GraphNodeKind::Route {
            line!(
                output,
                "        routes.extend_from_slice({}());",
                companion(node, "__scafra_metadata_")
            );
        }
    }
    line!(output, "        }}\n        routes\n    }}\n");
}

fn render_overrides(model: &GraphModel, output: &mut String) {
    line!(
        output,
        "    /// Values that replace a provider, normally in a test."
    );
    line!(
        output,
        "    #[derive(Default)]\n    pub struct Overrides {{\n        pub wanted: ::scafra::__private::Wanted,"
    );
    for index in 0..model.nodes.len() {
        line!(
            output,
            "        pub node_{index}: Option<{}>,",
            stored_type(model, index)
        );
    }
    for (index, slot) in model.trait_slots.iter().enumerate() {
        line!(
            output,
            "        pub trait_{index}: Option<::std::sync::Arc<{}>>,",
            slot.key
        );
    }
    line!(output, "    }}\n");

    for (index, node) in model.nodes.iter().enumerate() {
        let is_trait_object = node.key.starts_with("dyn ");
        if is_sink(node)
            || node.kind == GraphNodeKind::Controller
            || replacement_leader(model, index) != index
        {
            continue;
        }
        let shared = model.is_shared(index);
        if node
            .qualifier
            .as_deref()
            .is_some_and(|qualifier| qualifier.starts_with('#'))
        {
            // Copies of a transient component share the replacement.
            let copies = (0..model.nodes.len())
                .filter(|other| {
                    let other = &model.nodes[*other];
                    other.output_type == node.output_type
                        && other
                            .qualifier
                            .as_deref()
                            .is_some_and(|qualifier| qualifier.starts_with('#'))
                })
                .collect::<Vec<_>>();
            if !is_trait_object
                && copies.first() == Some(&index)
                && copies.iter().all(|copy| model.is_shared(*copy))
            {
                let body = copies
                    .iter()
                    .map(|copy| format!("self.node_{copy} = Some(value.clone());"))
                    .collect::<String>();
                render_replace(
                    output,
                    &format!("::std::sync::Arc<{}>", node.output_type),
                    None,
                    &body,
                );
            }
            continue;
        }
        if is_trait_object {
            continue;
        }
        let value = if node.flags.lazy {
            "::scafra::core::Lazy::ready(::std::sync::Arc::new(value))"
        } else if shared {
            "::std::sync::Arc::new(value)"
        } else {
            "value"
        };
        render_replace(
            output,
            &node.output_type,
            node.qualifier.as_deref(),
            &format!("self.node_{index} = Some({value});"),
        );
        if shared || node.flags.lazy {
            let value = if node.flags.lazy {
                "::scafra::core::Lazy::ready(value)"
            } else {
                "value"
            };
            render_replace(
                output,
                &format!("::std::sync::Arc<{}>", node.output_type),
                node.qualifier.as_deref(),
                &format!("self.node_{index} = Some({value});"),
            );
        }
    }
    for (index, slot) in model.trait_slots.iter().enumerate() {
        render_replace(
            output,
            &format!("::std::sync::Arc<{}>", slot.key),
            slot.qualifier.as_deref(),
            &format!("self.trait_{index} = Some(value);"),
        );
    }
}

fn render_replace(output: &mut String, ty: &str, qualifier: Option<&str>, body: &str) {
    match qualifier {
        None => line!(
            output,
            "    impl ::scafra::core::Replace<{ty}> for Overrides {{ fn replace(&mut self, value: {ty}) {{ {body} }} }}"
        ),
        Some(qualifier) => line!(
            output,
            "    impl ::scafra::core::Replace<::scafra::core::Qualified<{qualifier}, {ty}>> for Overrides {{ fn replace(&mut self, value: ::scafra::core::Qualified<{qualifier}, {ty}>) {{ let value = value.into_inner(); {body} }} }}"
        ),
    }
}

/// Debug builds read the files again, so a change is seen without a build.
fn render_assets(options: &RenderOptions, output: &mut String) {
    let directory = options.manifest_dir.join("static").display().to_string();
    line!(output, "    ::scafra::__scafra_if_web! {{");
    line!(
        output,
        "    #[cfg(debug_assertions)]\n    ::scafra::__private::inventory::submit! {{ ::scafra::web::AssetDirectory {{ directory: ::core::option::Option::Some({directory:?}), files: &[] }} }}"
    );
    line!(
        output,
        "    #[cfg(not(debug_assertions))]\n    ::scafra::__private::inventory::submit! {{ ::scafra::web::AssetDirectory {{ directory: ::core::option::Option::None, files: &["
    );
    for (name, path) in &options.assets {
        line!(output, "        ({name:?}, include_bytes!({path:?})),");
    }
    line!(output, "    ] }} }}");
    line!(output, "    }}\n");
}

fn render_application(model: &GraphModel, options: &RenderOptions, output: &mut String) {
    line!(output, "    /// SQL files compiled into the application.");
    line!(
        output,
        "    pub static MIGRATIONS: &[(i64, &str, &str)] = &["
    );
    for (version, description, path) in &options.migrations {
        line!(
            output,
            "        ({version}, {description:?}, include_str!({path:?})),"
        );
    }
    line!(output, "    ];\n");
    if !options.assets.is_empty() {
        render_assets(options, output);
    }

    line!(
        output,
        "    /// Loads every `Settings<T>` and `LiveSettings<T>` so startup can report all problems at once."
    );
    line!(output, "    pub fn check_settings(context: &::scafra::__private::GraphContext) -> Vec<::scafra::ConfigError> {{");
    line!(output, "        let mut problems = Vec::new();");
    for node in &model.nodes {
        if crate::link::is_settings(node) {
            line!(
                output,
                "        if let Err(error) = {}::load_from(context.loader()) {{ problems.push(error); }}",
                crate::types::with_turbofish(&node.output_type)
            );
        }
    }
    line!(output, "        problems\n    }}\n");
    let info = BuildInfo::read(&options.manifest_dir);
    line!(output, "    pub const INFO: ::scafra::foundation::AppInfo = ::scafra::foundation::AppInfo {{ name: env!(\"CARGO_PKG_NAME\"), version: env!(\"CARGO_PKG_VERSION\"), commit: {:?}, built_at: Some({:?}) }};", info.commit, info.time);
    // A release is built again when one of these changes.
    line!(output, "    #[cfg(not(debug_assertions))]\n    const _: (Option<&str>, Option<&str>) = (option_env!(\"SCAFRA_BUILD_COMMIT\"), option_env!(\"SOURCE_DATE_EPOCH\"));");
    for file in &info.files {
        line!(
            output,
            "    #[cfg(not(debug_assertions))]\n    const _: &str = include_str!({:?});",
            file.display().to_string()
        );
    }
    line!(output, "    pub static PROGRAM: ::scafra::__private::Program = ::scafra::__private::Program {{ info: INFO, manifest_dir: env!(\"CARGO_MANIFEST_DIR\"), migrations: MIGRATIONS, explanation: &EXPLANATION, check: check_settings, routes }};\n");

    if options.worker {
        let main = model
            .nodes
            .iter()
            .enumerate()
            .find(|(_, node)| node.kind == GraphNodeKind::Main);
        let (ty, value) = match main {
            Some((index, node)) => (
                node.output_type.clone(),
                format!("::scafra::core::__private::taken(&mut graph.hook_{index})"),
            ),
            None => ("()".to_owned(), "()".to_owned()),
        };
        line!(output, "    pub async fn boot_worker(context: &::scafra::__private::GraphContext, overrides: Overrides) -> Result<({ty}, ::scafra::core::LifecycleHooks, Resources), ::scafra::StartupError> {{");
        line!(output, "        context.set_migrations(MIGRATIONS);");
        line!(output, "        let mut graph = ::std::boxed::Box::pin(compose_async_in(context, overrides, context.config()?.shutdown.policy())).await?;");
        line!(output, "        let arguments = {value};");
        render_listeners(model, "context", output);
        line!(
            output,
            "        let hooks = context.add_hooks(graph.take_hooks());"
        );
        line!(
            output,
            "        Ok((arguments, hooks, graph.into_resources()))\n    }}\n"
        );
    }

    // Tests of a worker use this too: they need the components, not `main`.

    line!(output, "    ::scafra::__scafra_if_web! {{");
    line!(output, "    pub async fn boot(context: ::scafra::__private::GraphContext, overrides: Overrides) -> Result<::scafra::__private::Booted<Resources>, ::scafra::StartupError> {{");
    line!(output, "        context.set_migrations(MIGRATIONS);");
    line!(output, "        context.set_program(&PROGRAM);");
    line!(
        output,
        "        let policy = context.config()?.shutdown.policy();"
    );
    line!(
        output,
        "        let mut graph = ::std::boxed::Box::pin(compose_async_in(&context, overrides, policy)).await?;"
    );
    render_listeners(model, "context", output);
    line!(
        output,
        "        let hooks = context.add_hooks(graph.take_hooks());"
    );
    line!(
        output,
        "        let mut options = context.router_options()?;"
    );
    if let Some(layer) = &options.layer {
        line!(output, "        options.customize = Some({layer});");
    }
    line!(output, "        let (router, resources) = graph.build_finalized_router_with_options_and_resources(&options);");
    line!(
        output,
        "        ::scafra::__private::finish_boot(router, hooks, resources, policy).await"
    );
    line!(output, "    }}\n    }}");
}

pub(crate) fn render_node(node: &ModuleNode, indent: usize, output: &mut String) {
    let padding = "    ".repeat(indent);
    for (module_name, path) in &node.files {
        output.push_str(&format!(
            "{padding}#[path = {:?}]\n{padding}pub mod {module_name};\n",
            path.display().to_string()
        ));
    }
    for (module_name, child) in &node.children {
        output.push_str(&format!("{padding}pub mod {module_name} {{\n"));
        render_node(child, indent + 1, output);
        output.push_str(&format!("{padding}}}\n"));
    }
}
