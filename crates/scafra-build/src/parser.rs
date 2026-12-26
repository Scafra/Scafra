use std::{
    collections::{BTreeMap, BTreeSet},
    io,
};

use scafra_plan::GraphNodeKind;
use syn::{
    spanned::Spanned, Attribute, Field, Fields, FnArg, Item, ItemFn, ItemStruct, ItemTrait,
    PathArguments, ReturnType, Signature, Type, TypeParamBound, Visibility,
};

use crate::{
    generics::mark,
    link::link_graph,
    manifest::LibraryModule,
    model::{GraphDependency, GraphModel, GraphNode, NodeFlags, SourceFile},
    options::{
        ClientOptions, ComponentOptions, ComponentScope, EventOptions, HandlerKind,
        RepositoryOptions, HANDLERS,
    },
    routes::check_route_conflicts,
    types::{generic_types, has_cfg_test, scopes, Resolver, Scope},
};

#[derive(Clone, Copy, Default)]
pub(crate) struct ParseOptions {
    /// Private components are ordinary Rust, not graph entries.
    pub(crate) skip_private: bool,
    /// The arguments of `main` are injected (worker applications).
    pub(crate) inject_main: bool,
    /// The graph of a whole program, where an unused component is removed.
    pub(crate) application: bool,
}

pub(crate) type GraphResult = io::Result<Result<GraphModel, Vec<String>>>;

#[cfg(test)]
pub(crate) fn parse_graph(files: &[SourceFile]) -> GraphResult {
    parse_graph_with(files, &[], &[], ParseOptions::default())
}

pub(crate) fn parse_graph_with(
    files: &[SourceFile],
    tests: &[SourceFile],
    libraries: &[LibraryModule],
    options: ParseOptions,
) -> GraphResult {
    let aliases = libraries
        .iter()
        .flat_map(|library| library.aliases.iter().cloned())
        .collect::<BTreeMap<_, _>>();
    // A library can name a type of another one through its re-export.
    let mut library_nodes = libraries
        .iter()
        .flat_map(|library| library.nodes.iter().cloned())
        .collect::<Vec<_>>();
    for node in &mut library_nodes {
        crate::manifest::follow_aliases(node, &aliases);
    }
    let (test_nodes, test_errors) = crate::test_arguments::nodes(tests, aliases.clone());
    let (mut nodes, mut errors) = parse_nodes(files, aliases, options);
    nodes.extend(test_nodes);
    errors.extend(test_errors);
    errors.extend(check_route_conflicts(files));
    let modules = crate::boundaries::check(files).unwrap_or_else(|problems| {
        errors.extend(problems);
        Vec::new()
    });
    if !errors.is_empty() {
        return Ok(Err(errors));
    }
    nodes.extend(library_nodes);
    Ok(link_graph(nodes, options.application).map(|model| GraphModel { modules, ..model }))
}

/// Reads every component declaration without linking dependencies.
pub(crate) fn parse_nodes(
    files: &[SourceFile],
    aliases: BTreeMap<String, String>,
    options: ParseOptions,
) -> (Vec<GraphNode>, Vec<String>) {
    let scopes = scopes(files);
    let resolver = Resolver::new(&scopes, aliases);
    let context = ParseContext::new(&scopes, &resolver, options);
    let mut nodes = Vec::new();
    let mut errors = Vec::new();
    for scope in &scopes {
        for item in scope.items {
            let source = format!("{}:{}", scope.source_label, declaration_line(item));
            let result = match item {
                Item::Struct(item) if !has_cfg_test(&item.attrs) => {
                    context.parse_struct(item, scope, &source)
                }
                Item::Trait(item) if !has_cfg_test(&item.attrs) => {
                    context.parse_trait(item, scope, &source)
                }
                Item::Fn(item) if !has_cfg_test(&item.attrs) => {
                    context.parse_function(item, scope, &source)
                }
                _ => Ok(None),
            };
            match result {
                Ok(Some(node)) => nodes.push(node),
                Ok(None) => {}
                Err(error) => errors.push(error),
            }
        }
    }
    (nodes, errors)
}

pub(crate) struct ParseContext<'a> {
    resolver: &'a Resolver,
    options: ParseOptions,
    /// Traits implemented by each type, as trait object identities.
    implementations: BTreeMap<String, BTreeSet<String>>,
    /// The same for generic types: `(crate::Cache<$T>, dyn crate::Store<$T>)`.
    generic_implementations: Vec<(String, String)>,
    /// Types that derive `Clone` in the scanned source.
    cloneable: BTreeSet<String>,
}

impl<'a> ParseContext<'a> {
    pub(crate) fn new(scopes: &[Scope<'_>], resolver: &'a Resolver, options: ParseOptions) -> Self {
        let mut implementations = BTreeMap::<String, BTreeSet<String>>::new();
        let mut generic_implementations = Vec::new();
        let mut cloneable = BTreeSet::new();
        for scope in scopes {
            for item in scope.items {
                match item {
                    Item::Impl(item) if !has_cfg_test(&item.attrs) => {
                        let Some((None, path, _)) = &item.trait_ else {
                            continue;
                        };
                        let parameters = type_parameters(&item.generics);
                        let Ok(owner) = resolver.type_key(&scope.module, &item.self_ty) else {
                            continue;
                        };
                        let generic = owner.contains('<') || !parameters.is_empty();
                        if generic && path.is_ident("Clone") {
                            // The declaration of a template has no arguments.
                            cloneable.insert(owner.split('<').next().unwrap_or(&owner).to_owned());
                            continue;
                        }
                        if path.is_ident("Clone") {
                            cloneable.insert(owner);
                            continue;
                        }
                        let path = Type::Path(syn::TypePath {
                            qself: None,
                            path: path.clone(),
                        });
                        if let Ok(implemented) = resolver.type_key(&scope.module, &path) {
                            if generic {
                                generic_implementations.push((
                                    mark(&owner, &parameters),
                                    format!("dyn {}", mark(&implemented, &parameters)),
                                ));
                                continue;
                            }
                            implementations
                                .entry(owner)
                                .or_default()
                                .insert(format!("dyn {implemented}"));
                        }
                    }
                    Item::Struct(item) if derives_clone(&item.attrs) => {
                        cloneable.insert(format!("{}::{}", scope.module, item.ident));
                    }
                    _ => {}
                }
            }
        }
        Self {
            resolver,
            options,
            implementations,
            generic_implementations,
            cloneable,
        }
    }

    fn provides(&self, key: &str) -> Vec<String> {
        self.implementations
            .get(key)
            .map(|traits| traits.iter().cloned().collect())
            .unwrap_or_default()
    }

    fn parse_struct(
        &self,
        item: &ItemStruct,
        scope: &Scope<'_>,
        source: &str,
    ) -> Result<Option<GraphNode>, String> {
        let Some((kind, attribute)) = component_kind(&item.attrs) else {
            return Ok(None);
        };
        if !is_reachable(&item.vis, scope) {
            if self.options.skip_private {
                return Ok(None);
            }
            return Err(crate::with_code("SCF0107", format!(
                "Scafra graph declaration `{}` at {source} must be public so generated composition can call it",
                item.ident
            )));
        }
        let dependencies = match &item.fields {
            Fields::Named(fields) => fields.named.iter().collect::<Vec<_>>(),
            Fields::Unnamed(fields) => fields.unnamed.iter().collect(),
            Fields::Unit => Vec::new(),
        }
        .into_iter()
        .filter(|field| !is_state_field(field));
        let options = if kind == GraphNodeKind::Controller {
            ComponentOptions::default()
        } else {
            ComponentOptions::of(attribute).map_err(|error| format!("{error} at {source}"))?
        };
        // As in a route: `Arc<...>` is injected and the rest comes from the
        // request.
        let request = options.scope == ComponentScope::Request;
        let parameters = type_parameters(&item.generics);
        let dependencies = dependencies
            .filter(|field| !request || is_injected_argument(&field.ty))
            .map(|field| self.field_dependency(field, &parameters, scope, source))
            .collect::<Result<Vec<_>, _>>()?;
        let path = format!("{}::{}", scope.module, item.ident);
        let key = if parameters.is_empty() {
            path.clone()
        } else {
            format!("{path}<${}>", parameters.join(", $"))
        };
        let expression = if parameters.is_empty() {
            format!("{path}::new")
        } else {
            format!("<{key}>::new")
        };
        Ok(Some(GraphNode {
            kind,
            provider: format!("{path}::new"),
            output: item.ident.to_string(),
            output_type: if request {
                tuple_type(&dependencies)
            } else {
                key.clone()
            },
            source: source.to_owned(),
            dependencies,
            provides: self.provides(&key),
            qualifier: self.qualifier(&item.attrs, scope, source)?,
            provider_expression: expression,
            options,
            flags: NodeFlags {
                clone: self.cloneable.contains(&path),
                ..NodeFlags::default()
            },
            template: !parameters.is_empty(),
            implementations: self.templates_of(&path, &parameters),
            key,
        }))
    }

    /// A trait whose implementation is written by an attribute.
    fn parse_trait(
        &self,
        item: &ItemTrait,
        scope: &Scope<'_>,
        source: &str,
    ) -> Result<Option<GraphNode>, String> {
        let find = |name| find_attribute(&item.attrs, name);
        let (attribute, is_client) = match (find("repository"), find("http_client")) {
            (Some(attribute), _) => (attribute, false),
            (None, Some(attribute)) => (attribute, true),
            (None, None) => return Ok(None),
        };
        if !is_reachable(&item.vis, scope) {
            if self.options.skip_private {
                return Ok(None);
            }
            return Err(crate::with_code(
                "SCF0107",
                format!(
                "The trait `{}` at {source} must be public so generated composition can call it",
                item.ident
            ),
            ));
        }
        let mut provides = vec![format!("dyn {}::{}", scope.module, item.ident)];
        for bound in &item.supertraits {
            if let TypeParamBound::Trait(bound) = bound {
                let path = Type::Path(syn::TypePath {
                    qself: None,
                    path: bound.path.clone(),
                });
                let key = self
                    .resolver
                    .type_key(&scope.module, &path)
                    .map_err(|error| format!("{error} at {source}"))?;
                if key != "Send" && key != "Sync" {
                    provides.push(format!("dyn {key}"));
                }
            }
        }
        let failed = |error: syn::Error| format!("{error} at {source}");
        // `Orders` becomes `OrdersSqlx`, which needs the database, and
        // `Payments` becomes `PaymentsHttp`, which needs the clients.
        let (component, needed, name) = if is_client {
            let options = ClientOptions::of(attribute).map_err(failed)?;
            let name = format!("{}Http", item.ident);
            {
                let clients = syn::parse_quote!(::scafra_client::Clients);
                let clients = self
                    .resolver
                    .type_key(&scope.module, &clients)
                    .map_err(|error| format!("{error} at {source}"))?;
                (options.component, clients, name)
            }
        } else {
            let options = RepositoryOptions::of(attribute).map_err(failed)?;
            let database = options.driver.map_or_else(
                || "::scafra::data::Db".to_owned(),
                |driver| format!("::scafra::data::Db<::scafra::data::{driver}>"),
            );
            (options.component, database, format!("{}Sqlx", item.ident))
        };
        let key = format!("{}::{name}", scope.module);
        // On a repository it names the database, and on a client itself.
        let qualifier = self.qualifier(&item.attrs, scope, source)?;
        let (database_qualifier, client_qualifier) = if is_client {
            (None, qualifier)
        } else {
            (qualifier, None)
        };
        Ok(Some(GraphNode {
            kind: if is_client {
                GraphNodeKind::Service
            } else {
                GraphNodeKind::Repository
            },
            provider: format!("{key}::new"),
            output: name,
            output_type: key.clone(),
            source: source.to_owned(),
            dependencies: vec![GraphDependency::new(&needed, false, database_qualifier)],
            provides,
            qualifier: client_qualifier,
            provider_expression: format!("{key}::new"),
            options: component,
            flags: NodeFlags {
                clone: true,
                fallible: is_client,
                ..NodeFlags::default()
            },
            template: false,
            implementations: Vec::new(),
            key,
        }))
    }

    fn parse_function(
        &self,
        item: &ItemFn,
        scope: &Scope<'_>,
        source: &str,
    ) -> Result<Option<GraphNode>, String> {
        if let Some(attribute) =
            find_attribute(&item.attrs, "bean").or_else(|| find_attribute(&item.attrs, "provides"))
        {
            return self.parse_provider(item, attribute, scope, source);
        }
        let name = item.sig.ident.to_string();
        let kind = if ROUTE_ATTRIBUTES
            .iter()
            .any(|route| find_attribute(&item.attrs, route).is_some())
        {
            GraphNodeKind::Route
        } else if find_attribute(&item.attrs, "router").is_some() {
            GraphNodeKind::Router
        } else if find_attribute(&item.attrs, "on_start").is_some() {
            GraphNodeKind::StartHook
        } else if find_attribute(&item.attrs, "on_ready").is_some() {
            GraphNodeKind::ReadyHook
        } else if find_attribute(&item.attrs, "on_shutdown").is_some() {
            GraphNodeKind::ShutdownHook
        } else if find_attribute(&item.attrs, "on_event").is_some() {
            GraphNodeKind::EventListener
        } else if handler(&item.attrs).is_some() {
            GraphNodeKind::Handler
        } else if find_attribute(&item.attrs, "seed").is_some() {
            GraphNodeKind::SeedHook
        } else if self.options.inject_main && scope.module == "crate" && name == "main" {
            GraphNodeKind::Main
        } else {
            return Ok(None);
        };
        let mut dependencies = Vec::new();
        // The first argument of a listener is the event.
        let mut received = usize::from(kind == GraphNodeKind::EventListener);
        if let Some((handler, _)) = handler(&item.attrs) {
            received = usize::from(handler.receives);
            for ty in handler
                .needs(&item.attrs)
                .map_err(|error| format!("{error} at {source}"))?
            {
                dependencies.push(self.dependency(&ty, &[], &[], scope, source)?);
            }
        }
        for argument in item.sig.inputs.iter().skip(received) {
            let FnArg::Typed(argument) = argument else {
                return Err(format!("`{name}` at {source} cannot have a self receiver"));
            };
            // A route mixes injected services and Axum extractors. Everything
            // written as `Arc<...>` comes from the graph.
            if kind == GraphNodeKind::Route && !is_injected_in_route(argument) {
                continue;
            }
            dependencies.push(self.dependency(
                &argument.ty,
                &argument.attrs,
                &[],
                scope,
                source,
            )?);
        }
        let path = format!("{}::{name}", scope.module);
        Ok(Some(GraphNode {
            kind,
            provider: path.clone(),
            output: format!("{name}()"),
            key: format!("fn {path}"),
            output_type: tuple_type(&dependencies),
            source: source.to_owned(),
            dependencies,
            provides: Vec::new(),
            qualifier: None,
            provider_expression: path,
            options: hook_options(&item.attrs).map_err(|error| format!("{error} at {source}"))?,
            flags: NodeFlags::default(),
            template: false,
            implementations: Vec::new(),
        }))
    }

    fn parse_provider(
        &self,
        item: &ItemFn,
        attribute: &Attribute,
        scope: &Scope<'_>,
        source: &str,
    ) -> Result<Option<GraphNode>, String> {
        let name = &item.sig.ident;
        if !is_reachable(&item.vis, scope) {
            if self.options.skip_private && attribute.path().is_ident("bean") {
                return Ok(None);
            }
            return Err(crate::with_code("SCF0107", format!(
                "Scafra graph bean `{name}` at {source} must be public so generated composition can call it"
            )));
        }
        let options =
            ComponentOptions::of(attribute).map_err(|error| format!("{error} at {source}"))?;
        let request = options.scope == ComponentScope::Request;
        let parameters = type_parameters(&item.sig.generics);
        let dependencies =
            self.signature_dependencies(&item.sig, request, &parameters, scope, source)?;
        let (output, fallible) =
            provider_output(&item.sig.output).map_err(|error| format!("{error} at {source}"))?;
        let mut resolved = self
            .resolver
            .resolve(&scope.module, output)
            .map_err(|error| format!("Scafra provider `{name}` at {source}: {error}"))?;
        resolved.key = mark(&resolved.key, &parameters);
        if let Some(open) = undetermined(&resolved.key, &parameters) {
            return Err(crate::with_code("SCF0110", format!(
                "Scafra provider `{name}` at {source}: cannot tell which `{open}` is meant, because the returned type does not mention it"
            )));
        }
        let external = !resolved.key.trim_start_matches("dyn ").starts_with("crate");
        let asynchronous = item.sig.asyncness.is_some();
        let path = format!("{}::{name}", scope.module);
        let mut provides = self.provides(&resolved.key);
        provides.retain(|provided| *provided != resolved.key);
        Ok(Some(GraphNode {
            kind: GraphNodeKind::Bean,
            provider: path.clone(),
            output: crate::types::short_name(&resolved.key),
            output_type: if request {
                tuple_type(&dependencies)
            } else {
                resolved.key.clone()
            },
            source: source.to_owned(),
            dependencies,
            provides,
            qualifier: self.qualifier(&item.attrs, scope, source)?,
            provider_expression: if parameters.is_empty() {
                path
            } else {
                format!("{path}::<${}>", parameters.join(", $"))
            },
            options,
            flags: NodeFlags {
                fallible,
                // A request-scoped provider runs later, in its own companion.
                asynchronous: asynchronous && !request,
                // A client from another crate is normally a cheap handle. The
                // compiler still checks that it implements `Clone` when more
                // than one component owns it.
                clone: external || self.cloneable.contains(base(&resolved.key)),
                returns_arc: resolved.shared,
                // Nobody can implement `AsyncResource` for a foreign type.
                managed: asynchronous && !external && !request,
                ..NodeFlags::default()
            },
            template: !parameters.is_empty(),
            implementations: self.templates_of(base(&resolved.key), &parameters),
            key: resolved.key,
        }))
    }

    fn signature_dependencies(
        &self,
        signature: &Signature,
        request: bool,
        parameters: &[String],
        scope: &Scope<'_>,
        source: &str,
    ) -> Result<Vec<GraphDependency>, String> {
        signature
            .inputs
            .iter()
            .filter(|argument| {
                !request
                    || !matches!(argument, FnArg::Typed(argument) if !is_injected_argument(&argument.ty))
            })
            .map(|argument| match argument {
                FnArg::Typed(argument) => {
                    self.dependency(&argument.ty, &argument.attrs, parameters, scope, source)
                }
                FnArg::Receiver(_) => Err(format!(
                    "bean providers cannot have a self receiver at {source}"
                )),
            })
            .collect()
    }

    fn field_dependency(
        &self,
        field: &Field,
        parameters: &[String],
        scope: &Scope<'_>,
        source: &str,
    ) -> Result<GraphDependency, String> {
        self.dependency(&field.ty, &field.attrs, parameters, scope, source)
    }

    /// Traits that a generic type implements for some or all of its types.
    fn templates_of(&self, path: &str, parameters: &[String]) -> Vec<(String, String)> {
        if parameters.is_empty() {
            return Vec::new();
        }
        self.generic_implementations
            .iter()
            .filter(|(owner, _)| base(owner) == path)
            .cloned()
            .collect()
    }

    pub(crate) fn dependency(
        &self,
        ty: &Type,
        attributes: &[Attribute],
        parameters: &[String],
        scope: &Scope<'_>,
        source: &str,
    ) -> Result<GraphDependency, String> {
        let resolved = self
            .resolver
            .resolve(&scope.module, ty)
            .map_err(|error| format!("graph dependency: {error} at {source}"))?;
        Ok(GraphDependency::new(
            mark(&resolved.key, parameters),
            resolved.shared,
            self.qualifier(attributes, scope, source)?,
        ))
    }

    fn qualifier(
        &self,
        attributes: &[Attribute],
        scope: &Scope<'_>,
        source: &str,
    ) -> Result<Option<String>, String> {
        let Some(attribute) = find_attribute(attributes, "qualifier") else {
            return Ok(None);
        };
        let path = attribute.parse_args::<syn::Path>().map_err(|_| {
            format!("`#[qualifier(...)]` at {source} takes the path of a marker type")
        })?;
        Ok(Some(self.resolver.resolve_path_name(&scope.module, &path)))
    }
}

pub(crate) const ROUTE_ATTRIBUTES: &[&str] =
    &["get", "post", "put", "patch", "delete", "head", "options"];

/// Arguments written as `Arc<...>` or `Lazy<...>`, also in an `Option` or a
/// `Vec`, and Scafra's own services are injected; the rest are extractors.
pub fn is_injected_argument(ty: &Type) -> bool {
    let Type::Path(path) = ty else {
        return false;
    };
    let Some(segment) = path.path.segments.last() else {
        return false;
    };
    if segment.ident == "Option" || segment.ident == "Vec" {
        return matches!(generic_types(&path.path).as_slice(), [inner]
            if matches!(inner, Type::Path(path)
                if path.path.segments.last().is_some_and(|segment| segment.ident == "Arc")));
    }
    [
        "Arc",
        "Lazy",
        "Settings",
        "LiveSettings",
        "Db",
        "Tasks",
        "Events",
        "Jobs",
        "JobQueue",
        "Clock",
        "Meter",
        "Audit",
        "Passwords",
        "Sessions",
        "Mailer",
        "Redis",
        "Messages",
        "Caches",
        "Clients",
        "PublicWeb",
        "Orm",
        "ApiKeys",
        "Passkeys",
        "Storage",
        "Notifications",
        "Channels",
        "Translations",
        "Flags",
        "Ldap",
        "Batches",
        "Ai",
        "Documents",
        "Tools",
    ]
    .iter()
    .any(|name| segment.ident == name)
}

/// An argument of a route. `#[inject]` marks a component that is not in an
/// `Arc`, such as the client of an extension.
pub fn is_injected_in_route(argument: &syn::PatType) -> bool {
    is_injected_argument(&argument.ty) || find_attribute(&argument.attrs, "inject").is_some()
}

/// Fields that hold state of the component and are not injected.
pub fn is_state_field(field: &Field) -> bool {
    field.attrs.iter().any(|attribute| {
        attribute
            .path()
            .segments
            .last()
            .is_some_and(|segment| segment.ident == "state")
    }) || matches!(&field.ty, Type::Path(path)
        if path.path.segments.last().is_some_and(|segment| segment.ident == "PhantomData"))
}

fn type_parameters(generics: &syn::Generics) -> Vec<String> {
    generics
        .type_params()
        .map(|parameter| parameter.ident.to_string())
        .collect()
}

/// A type parameter that nothing in the returned type decides.
fn undetermined<'a>(key: &str, parameters: &'a [String]) -> Option<&'a str> {
    parameters.iter().map(String::as_str).find(|parameter| {
        !key.split('$').skip(1).any(|part| {
            part.strip_prefix(parameter).is_some_and(|rest| {
                !rest.starts_with(|next: char| next.is_alphanumeric() || next == '_')
            })
        })
    })
}

/// `crate::Cache<$T>` without its arguments.
fn base(key: &str) -> &str {
    key.split('<').next().unwrap_or(key)
}

/// The arguments of a function that the graph calls later.
pub(crate) fn tuple_type(dependencies: &[GraphDependency]) -> String {
    let types = dependencies
        .iter()
        .map(|dependency| {
            if dependency.shared {
                format!("::std::sync::Arc<{}>, ", dependency.key)
            } else {
                format!("{}, ", dependency.key)
            }
        })
        .collect::<String>();
    format!("({})", types.trim_end())
}

/// The kind of handler that a function is.
fn handler(attributes: &[Attribute]) -> Option<(&'static HandlerKind, &Attribute)> {
    HANDLERS.iter().find_map(|handler| {
        find_attribute(attributes, handler.attribute).map(|attribute| (handler, attribute))
    })
}

fn hook_options(attributes: &[Attribute]) -> syn::Result<ComponentOptions> {
    if let Some((handler, attribute)) = handler(attributes) {
        return (handler.component)(attribute);
    }
    if let Some(attribute) = find_attribute(attributes, "on_event") {
        return EventOptions::of(attribute).map(|options| options.component);
    }
    ["on_start", "on_ready", "on_shutdown", "seed"]
        .into_iter()
        .find_map(|name| find_attribute(attributes, name))
        .map_or_else(|| Ok(ComponentOptions::default()), ComponentOptions::of)
}

/// Returns the line containing the Rust declaration keyword, rather than the
/// item's ordinal in the parsed file or the line of an outer attribute.
///
/// Graph source labels are shown to application developers in generated
/// reports and diagnostics. Keeping this choice in one helper makes the
/// build-time and generated metadata paths use the same source convention.
fn declaration_line(item: &Item) -> usize {
    match item {
        Item::Struct(item) => item.struct_token.span().start().line,
        Item::Fn(item) => item.sig.fn_token.span().start().line,
        Item::Trait(item) => item.trait_token.span().start().line,
        _ => item.span().start().line,
    }
}

fn component_kind(attributes: &[Attribute]) -> Option<(GraphNodeKind, &Attribute)> {
    [
        ("bean", GraphNodeKind::Bean),
        ("service", GraphNodeKind::Service),
        ("component", GraphNodeKind::Component),
        ("repository", GraphNodeKind::Repository),
        ("controller", GraphNodeKind::Controller),
    ]
    .into_iter()
    .find_map(|(name, kind)| find_attribute(attributes, name).map(|attribute| (kind, attribute)))
}

pub(crate) fn find_attribute<'a>(attributes: &'a [Attribute], name: &str) -> Option<&'a Attribute> {
    attributes.iter().find(|attribute| {
        attribute
            .path()
            .segments
            .last()
            .is_some_and(|segment| segment.ident == name)
    })
}

fn derives_clone(attributes: &[Attribute]) -> bool {
    attributes.iter().any(|attribute| {
        attribute.path().is_ident("derive")
            && attribute
                .parse_args_with(
                    syn::punctuated::Punctuated::<syn::Path, syn::Token![,]>::parse_terminated,
                )
                .is_ok_and(|paths| paths.iter().any(|path| path.is_ident("Clone")))
    })
}

/// Generated code lives in a child of the crate root, so it can use private
/// items of the root but only visible items of other modules.
fn is_reachable(visibility: &Visibility, scope: &Scope<'_>) -> bool {
    scope.module == "crate" || matches!(visibility, Visibility::Public(_))
}

fn provider_output(return_type: &ReturnType) -> Result<(&Type, bool), String> {
    let ReturnType::Type(_, ty) = return_type else {
        return Err("graph bean providers must declare a concrete return type".to_owned());
    };
    if let Type::Path(path) = ty.as_ref() {
        if let Some(segment) = path.path.segments.last() {
            if segment.ident == "Result" {
                let PathArguments::AngleBracketed(arguments) = &segment.arguments else {
                    return Err("fallible graph beans must return Result<Output, Error>".to_owned());
                };
                let types = generic_types(&path.path);
                if !matches!(types.len(), 1 | 2) || arguments.args.len() != types.len() {
                    return Err("fallible graph beans must return Result<Output, Error>".to_owned());
                }
                return Ok((types[0], true));
            }
        }
    }
    Ok((ty, false))
}
