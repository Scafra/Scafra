//! Parts shared by controller routes and route functions.

use proc_macro2::{Ident, Span, TokenStream};
use quote::{quote, quote_spanned};
use syn::{
    ext::IdentExt,
    parse::{Parse, ParseStream},
    punctuated::Punctuated,
    spanned::Spanned,
    Attribute, Error, Expr, FnArg, GenericArgument, Lit, LitInt, LitStr, Meta, Pat, PathArguments,
    Result, ReturnType, Signature, Token, Type,
};

const METHODS: [&str; 7] = ["get", "post", "put", "patch", "delete", "head", "options"];

/// One method and path, for example `#[get("/{id}")]`.
pub(crate) struct Route {
    pub(crate) method: &'static str,
    pub(crate) path: LitStr,
}

impl Route {
    pub(crate) fn new(method: &str, path: LitStr) -> Result<Self> {
        let method = METHODS
            .into_iter()
            .find(|name| *name == method)
            .ok_or_else(|| Error::new_spanned(&path, "unknown HTTP method"))?;
        let value = path.value();
        if !value.is_empty() && !value.starts_with('/') {
            return Err(Error::new_spanned(
                &path,
                "a route path must start with '/', for example \"/orders/{id}\"",
            ));
        }
        if value
            .split('/')
            .any(|segment| segment.starts_with(':') || segment.starts_with('*'))
        {
            return Err(Error::new_spanned(
                &path,
                "write a path parameter as `{id}` and the rest of a path as `{*rest}`",
            ));
        }
        Ok(Self { method, path })
    }

    /// The same route where a version is written in its path.
    pub(crate) fn in_version(&self, version: u32) -> Self {
        let written = self.path.value();
        let path = if version == 0 {
            written
        } else if written.contains("{version}") {
            written.replacen("{version}", &format!("v{version}"), 1)
        } else {
            format!("/v{version}{written}")
        };
        Self {
            method: self.method,
            path: LitStr::new(&path, self.path.span()),
        }
    }

    pub(crate) fn method_literal(&self) -> LitStr {
        LitStr::new(&self.method.to_uppercase(), Span::call_site())
    }

    pub(crate) fn method_ident(&self) -> syn::Ident {
        syn::Ident::new(self.method, Span::call_site())
    }
}

/// Everything Scafra reads from the attributes of a handler.
pub(crate) struct RouteAttributes {
    pub(crate) routes: Vec<Route>,
    pub(crate) policy: RoutePolicyArgs,
    pub(crate) layers: Vec<Expr>,
    pub(crate) limits: Option<Limits>,
    /// Empty when the route does not say a version.
    pub(crate) versions: Vec<u32>,
    pub(crate) documentation: Vec<LitStr>,
}

impl RouteAttributes {
    /// Removes the attributes from the handler, so they do not run again.
    pub(crate) fn take(attributes: &mut Vec<Attribute>) -> Result<Self> {
        let mut routes = Vec::new();
        for attribute in attributes.iter() {
            if let Some(method) = route_method(attribute) {
                routes.push(Route::new(method, attribute.parse_args()?)?);
            }
        }
        let policy = parse_route_policy(attributes)?;
        let layers = take_layers(attributes)?;
        let versions = take_versions(attributes)?;
        let limits = take_limits(attributes)?;
        let repeated = take_repeated(attributes, &routes)?;
        let layers = limits
            .iter()
            .flat_map(Limits::layers)
            .chain(repeated)
            .chain(layers)
            .collect();
        let documentation = documentation(attributes);
        attributes.retain(|attribute| {
            route_method(attribute).is_none() && !is_policy_attribute(attribute)
        });
        Ok(Self {
            routes,
            policy,
            layers,
            limits,
            versions,
            documentation,
        })
    }
}

pub(crate) fn take_layers(attributes: &mut Vec<Attribute>) -> Result<Vec<Expr>> {
    let mut layers = Vec::new();
    for attribute in attributes.iter().filter(|attribute| is(attribute, "layer")) {
        layers.push(attribute.parse_args()?);
    }
    attributes.retain(|attribute| !is(attribute, "layer"));
    Ok(layers)
}

/// `#[limits(body = "2GB", timeout = "10m")]`
pub(crate) struct Limits {
    pub(crate) body: Option<usize>,
    pub(crate) timeout: Option<u64>,
    pub(crate) rate: Option<scafra_plan::Rate>,
    by: Option<syn::Path>,
}

impl Parse for Limits {
    fn parse(input: ParseStream<'_>) -> Result<Self> {
        let mut limits = Self {
            body: None,
            timeout: None,
            rate: None,
            by: None,
        };
        let entries = Punctuated::<syn::MetaNameValue, Token![,]>::parse_terminated(input)?;
        for entry in &entries {
            if entry.path.is_ident("body") {
                limits.body = Some(bytes(&entry.value)?);
            } else if entry.path.is_ident("timeout") {
                limits.timeout = Some(crate::parse::milliseconds(&entry.value)?);
            } else if entry.path.is_ident("rate") {
                limits.rate = Some(rate(&entry.value)?);
            } else if entry.path.is_ident("by") {
                let Expr::Path(by) = &entry.value else {
                    return Err(Error::new_spanned(
                        &entry.value,
                        "write `by = ip`, `by = user` or the name of a function",
                    ));
                };
                limits.by = Some(by.path.clone());
            } else {
                return Err(Error::new_spanned(
                    &entry.path,
                    "`#[limits]` accepts `body`, `timeout`, `rate` and `by`",
                ));
            }
        }
        if entries.is_empty() {
            return Err(
                input.error("write `body = \"10MB\"`, `timeout = \"5m\"` or `rate = \"5/1m\"`")
            );
        }
        if let (Some(by), None) = (&limits.by, &limits.rate) {
            return Err(Error::new_spanned(by, "`by` belongs to `rate = \"5/1m\"`"));
        }
        Ok(limits)
    }
}

impl Limits {
    fn layers(&self) -> Vec<Expr> {
        // Extractors such as `Json` have a ceiling of their own.
        let body = self.body.map(
            |body| syn::parse_quote!(::scafra::web::axum::extract::DefaultBodyLimit::max(#body)),
        );
        let rate = self.rate.map(|rate| {
            let (requests, seconds) = (rate.requests, rate.per.as_secs());
            let by = match &self.by {
                None => quote!(),
                Some(by) if by.is_ident("ip") => quote!(),
                Some(by) if by.is_ident("user") => quote!(.by_user()),
                Some(by) => quote!(.by(#by)),
            };
            syn::parse_quote!(::scafra::web::RateLimit::new(
                #requests,
                ::core::time::Duration::from_secs(#seconds),
            )#by)
        });
        body.into_iter().chain(rate).collect()
    }

    pub(crate) fn register(
        &self,
        controller: &TokenStream,
        route: &Route,
        prefix: &TokenStream,
    ) -> TokenStream {
        let method = route.method_literal();
        let path = &route.path;
        let body = match self.body {
            Some(body) => quote!(::core::option::Option::Some(#body)),
            None => quote!(::core::option::Option::None),
        };
        let timeout = match self.timeout {
            Some(timeout) => quote! {
                ::core::option::Option::Some(::core::time::Duration::from_millis(#timeout))
            },
            None => quote!(::core::option::Option::None),
        };
        quote! {
            ::scafra::web::__private::inventory::submit! {
                ::scafra::web::RouteLimits {
                    controller: #controller,
                    method: #method,
                    prefix: #prefix,
                    path: #path,
                    body: #body,
                    timeout: #timeout,
                }
            }
        }
    }
}

/// Reads `"500KB"`, `"10MB"` or `"2GB"`.
fn bytes(value: &Expr) -> Result<usize> {
    let wrong = || {
        Error::new_spanned(
            value,
            "write a size as `\"500KB\"`, `\"10MB\"` or `\"2GB\"`",
        )
    };
    let Expr::Lit(syn::ExprLit {
        lit: Lit::Str(text),
        ..
    }) = value
    else {
        return Err(wrong());
    };
    let written = text.value();
    let split = written
        .find(|character: char| !character.is_ascii_digit())
        .unwrap_or(written.len());
    let (number, unit) = written.split_at(split);
    let factor = match unit.trim() {
        "B" => 1,
        "KB" => 1 << 10,
        "MB" => 1 << 20,
        "GB" => 1_usize << 30,
        _ => 0,
    };
    number
        .parse::<usize>()
        .ok()
        .and_then(|number| number.checked_mul(factor))
        .filter(|bytes| *bytes > 0)
        .ok_or_else(wrong)
}

fn rate(value: &Expr) -> Result<scafra_plan::Rate> {
    let Expr::Lit(syn::ExprLit {
        lit: syn::Lit::Str(text),
        ..
    }) = value
    else {
        return Err(Error::new_spanned(value, "write a rate such as `\"5/1m\"`"));
    };
    text.value()
        .parse()
        .map_err(|problem: String| Error::new_spanned(text, problem))
}

fn take_limits(attributes: &mut Vec<Attribute>) -> Result<Option<Limits>> {
    let mut limits = None;
    for attribute in attributes
        .iter()
        .filter(|attribute| is(attribute, "limits"))
    {
        if limits.replace(attribute.parse_args()?).is_some() {
            return Err(Error::new_spanned(attribute, "write `#[limits]` only once"));
        }
    }
    attributes.retain(|attribute| !is(attribute, "limits"));
    Ok(limits)
}

/// `#[etag]` and `#[idempotent(keep = "24h", required)]`
fn take_repeated(attributes: &mut Vec<Attribute>, routes: &[Route]) -> Result<Vec<Expr>> {
    let mut layers = Vec::new();
    let only = |attribute: &Attribute, reads: bool, problem: &str| {
        let fits = |route: &Route| matches!(route.method, "get" | "head") == reads;
        if routes.iter().all(fits) {
            Ok(())
        } else {
            Err(Error::new_spanned(attribute, problem))
        }
    };
    for attribute in attributes.iter() {
        if is(attribute, "etag") {
            attribute.meta.require_path_only()?;
            only(attribute, true, "`#[etag]` is for routes with `#[get]`")?;
            layers.push(syn::parse_quote!(::scafra::web::Conditional));
        } else if is(attribute, "idempotent") {
            only(
                attribute,
                false,
                "`#[get]` can be repeated already; remove `#[idempotent]`",
            )?;
            let mut options = quote!();
            if !matches!(attribute.meta, syn::Meta::Path(_)) {
                for option in attribute
                    .parse_args_with(Punctuated::<syn::Meta, Token![,]>::parse_terminated)?
                {
                    options.extend(match &option {
                        syn::Meta::Path(path) if path.is_ident("required") => quote!(.required()),
                        syn::Meta::NameValue(entry) if entry.path.is_ident("keep") => {
                            let keep = crate::parse::milliseconds(&entry.value)?;
                            quote!(.keep(::core::time::Duration::from_millis(#keep)))
                        }
                        other => {
                            return Err(Error::new_spanned(
                                other,
                                "`#[idempotent]` accepts `keep = \"24h\"` and `required`",
                            ))
                        }
                    });
                }
            }
            layers.push(syn::parse_quote!(::scafra::web::Idempotent::new()#options));
        }
    }
    attributes.retain(|attribute| !is(attribute, "etag") && !is(attribute, "idempotent"));
    Ok(layers)
}

/// `#[version(2)]` or `#[version(1, 2)]`
fn take_versions(attributes: &mut Vec<Attribute>) -> Result<Vec<u32>> {
    let mut versions = Vec::new();
    for attribute in attributes
        .iter()
        .filter(|attribute| is(attribute, "version"))
    {
        for number in
            attribute.parse_args_with(Punctuated::<LitInt, Token![,]>::parse_terminated)?
        {
            let version = version_number(&number)?;
            if versions.contains(&version) {
                return Err(Error::new_spanned(number, "this version is written twice"));
            }
            versions.push(version);
        }
        if versions.is_empty() {
            return Err(Error::new_spanned(
                attribute,
                "write a version, for example `#[version(1)]`",
            ));
        }
    }
    attributes.retain(|attribute| !is(attribute, "version"));
    Ok(versions)
}

pub(crate) fn version_number(number: &LitInt) -> Result<u32> {
    match number.base10_parse() {
        Ok(0) | Err(_) => Err(Error::new_spanned(
            number,
            "a version is a whole number from 1",
        )),
        Ok(version) => Ok(version),
    }
}

/// `#[version]`, a policy and `#[layer]` say something about a route.
pub(crate) fn is_route_option(attribute: &Attribute) -> bool {
    is_policy_attribute(attribute)
        || ["layer", "limits", "version", "etag", "idempotent"]
            .iter()
            .any(|name| is(attribute, name))
}

/// Connects a route with its version, so requests can be moved to it.
pub(crate) fn register_version(
    controller: &TokenStream,
    route: &Route,
    prefix: &TokenStream,
    written: (&TokenStream, &LitStr),
    version: &TokenStream,
) -> TokenStream {
    let method = route.method_literal();
    let path = &route.path;
    let (written_prefix, written_path) = written;
    quote! {
        ::scafra::web::__private::inventory::submit! {
            ::scafra::web::VersionedRoute {
                controller: #controller,
                method: #method,
                prefix: #prefix,
                path: #path,
                written_prefix: #written_prefix,
                written_path: #written_path,
                version: #version,
            }
        }
    }
}

pub(crate) fn is(attribute: &Attribute, name: &str) -> bool {
    attribute
        .path()
        .segments
        .last()
        .is_some_and(|segment| segment.ident == name)
        && !attribute.path().is_ident("derive")
}

pub(crate) fn route_method(attribute: &Attribute) -> Option<&'static str> {
    METHODS.into_iter().find(|name| is(attribute, name))
}

pub(crate) fn is_policy_attribute(attribute: &Attribute) -> bool {
    ["public", "authenticated", "roles", "scopes"]
        .iter()
        .any(|name| is(attribute, name))
}

pub(crate) fn documentation(attributes: &[Attribute]) -> Vec<LitStr> {
    attributes
        .iter()
        .filter_map(|attribute| match &attribute.meta {
            Meta::NameValue(meta) if meta.path.is_ident("doc") => match &meta.value {
                Expr::Lit(expression) => match &expression.lit {
                    Lit::Str(text) => Some(text.clone()),
                    _ => None,
                },
                _ => None,
            },
            _ => None,
        })
        .collect()
}

/// Calls a handler. With the feature `hotpatch` the call goes through a table,
/// where new code takes the place of the old one while the application runs.
pub(crate) fn replaceable(call: &TokenStream, values: &[Ident]) -> TokenStream {
    if !cfg!(feature = "hotpatch") {
        return quote!(#call.await);
    }
    quote! {
        ::scafra::__private::replaceable(
            (#(#values,)*),
            |(#(#values,)*)| ::std::boxed::Box::pin(async move { #call.await }),
        ).await
    }
}

/// `answer`, the awaited call of a route, passed through a function that
/// requires `IntoResponse` at the return type. Without it a return type that
/// cannot be an answer, such as `Json<T>` without `T: Serialize`, only makes
/// the whole function not an Axum `Handler`, and the compiler does not say
/// why. With it, the compiler names the missing trait at the return type.
/// Types that work already implement `IntoResponse`, so they are unchanged.
pub(crate) fn require_answer(answer: &TokenStream, output: &ReturnType) -> TokenStream {
    // `()` is an answer.
    let ReturnType::Type(_, ty) = output else {
        return answer.clone();
    };
    // The error is reported at the value that is passed, so the value is
    // named with the span of the return type.
    let value = quote_spanned!(ty.span()=> scafra_route_answer);
    quote! {{
        #[inline(always)]
        fn __scafra_route_answer<T: ::scafra::web::axum::response::IntoResponse>(
            answer: T,
        ) -> T {
            answer
        }
        let #value = #answer;
        __scafra_route_answer(#value)
    }}
}

/// The arguments of a handler after the receiver.
pub(crate) fn typed_arguments(signature: &Signature) -> Result<Vec<(&Pat, &Type)>> {
    signature
        .inputs
        .iter()
        .filter_map(|argument| match argument {
            FnArg::Typed(argument) => Some(Ok((argument.pat.as_ref(), argument.ty.as_ref()))),
            FnArg::Receiver(receiver) if signature.inputs.first() == Some(argument) => {
                let _ = receiver;
                None
            }
            FnArg::Receiver(receiver) => Some(Err(Error::new_spanned(
                receiver,
                "only '&self' may be used as the controller receiver",
            ))),
        })
        .collect()
}

/// Registers the API description of one route.
pub(crate) fn describe(
    controller: &TokenStream,
    prefix: &TokenStream,
    route: &Route,
    documentation: &[LitStr],
    inputs: &[&Type],
    signature: &Signature,
) -> TokenStream {
    let handler = signature.ident.unraw().to_string();
    let method = route.method_literal();
    let path = &route.path;
    let probe = quote!(::scafra::web::openapi::__private::probe);
    let inputs = inputs
        .iter()
        .filter(|ty| can_describe(ty))
        .map(|ty| quote!((&#probe::Probe::<#ty>::new()).input(operation);));
    let output = match &signature.output {
        ReturnType::Type(_, ty) if can_describe(ty) => quote! {
            (&#probe::Probe::<#ty>::new()).output(operation);
            (&#probe::Probe::<#ty>::new()).problems(operation);
        },
        _ => quote!(),
    };
    quote! {
        ::scafra::__scafra_if_openapi! {
            ::scafra::web::openapi::__private::inventory::submit! {
                ::scafra::web::openapi::RouteDocumentation {
                    controller: #controller,
                    method: #method,
                    prefix: #prefix,
                    path: #path,
                    handler: #handler,
                    text: &[#(#documentation),*],
                    describe: |operation| {
                        #[allow(unused_imports)]
                        use #probe::{
                            Input as _, Output as _, Problems as _, UnknownInput as _,
                            UnknownOutput as _, UnknownProblems as _,
                        };
                        let _ = &operation;
                        #(#inputs)*
                        #output
                    },
                }
            }
        }
    }
}

/// A compile error at `span` unless the application has the `security`
/// feature of `scafra`; the router would refuse to start without it.
///
/// `scafra::__scafra_require_security!` would say it in words, but it is new
/// in 2.0.1, and the crates of 2.0.0 ask for `scafra-macros` with `^2.0.0`:
/// an application that keeps `scafra = "=2.0.0"` gets these macros with a
/// `scafra` that has no such macro. The module `scafra::security` exists
/// exactly when the feature is selected, since 2.0.0, so its import is the
/// check. The compiler says that the module is behind the `security` feature.
pub(crate) fn require_security(span: Span) -> TokenStream {
    quote_spanned! {span=>
        const _: () = {
            #[allow(unused_imports)]
            use ::scafra::security as _;
        };
    }
}

/// Extractors that read the request body. Axum lets only the last argument
/// of a handler do that.
const BODY_EXTRACTORS: [&str; 5] = ["Json", "JsonBody", "Form", "Multipart", "Bytes"];

fn last_segment(ty: &Type) -> Option<&syn::PathSegment> {
    match ty {
        Type::Path(path) if path.qself.is_none() => path.path.segments.last(),
        _ => None,
    }
}

fn first_type_argument(segment: &syn::PathSegment) -> Option<&Type> {
    let PathArguments::AngleBracketed(arguments) = &segment.arguments else {
        return None;
    };
    arguments.args.iter().find_map(|argument| match argument {
        GenericArgument::Type(ty) => Some(ty),
        _ => None,
    })
}

/// `Json<T>`, and `Valid<Json<T>>` or `Option<Json<T>>` around it.
fn body_extractor(ty: &Type) -> Option<&'static str> {
    let segment = last_segment(ty)?;
    if let Some(name) = BODY_EXTRACTORS
        .into_iter()
        .find(|name| segment.ident == name)
    {
        return Some(name);
    }
    if segment.ident == "Valid" || segment.ident == "Option" {
        return body_extractor(first_type_argument(segment)?);
    }
    None
}

/// The extractors of a handler, in their order. Only the last may read the
/// body; otherwise the handler is not an Axum handler, and the compiler says
/// only that a trait is missing.
pub(crate) fn check_extractor_order(extractors: &[&Type]) -> Result<()> {
    for (index, ty) in extractors.iter().enumerate() {
        let Some(name) = body_extractor(ty) else {
            continue;
        };
        if let Some(next) = extractors.get(index + 1) {
            let next = last_segment(next).map_or_else(
                || "the other arguments".to_owned(),
                |segment| format!("`{}`", segment.ident),
            );
            return Err(Error::new_spanned(
                ty,
                format!(
                    "`{name}` reads the request body, so it must be the last argument of the route; move it after {next}"
                ),
            ));
        }
    }
    Ok(())
}

/// `Path<T>` from Axum or Scafra; `std::path::Path` cannot be an argument.
fn is_path_extractor(ty: &Type) -> bool {
    last_segment(ty).is_some_and(|segment| {
        segment.ident == "Path" && matches!(segment.arguments, PathArguments::AngleBracketed(_))
    })
}

/// A route function takes `Path` but its path has no `{name}`, or a tuple
/// with another number of values than the path has parameters. The whole
/// path is known here, since a route function has no controller prefix, so
/// the request would always fail.
pub(crate) fn check_path_parameters(paths: &[LitStr], extractors: &[&Type]) -> Result<()> {
    let Some(extractor) = extractors.iter().find(|ty| is_path_extractor(ty)) else {
        return Ok(());
    };
    let Some(path) = paths.iter().find(|path| !path.value().contains('{')) else {
        return check_tuple_length(paths, extractor);
    };
    let written = path.value();
    let example = format!("{}/{{id}}", written.trim_end_matches('/'));
    Err(Error::new_spanned(
        extractor,
        format!(
            "`Path` reads a parameter of the route path, but `{written}` has none; write it in braces, for example `\"{example}\"`"
        ),
    ))
}

/// Axum gives a tuple only as many parameters as the path has, and answers
/// 500 otherwise.
fn check_tuple_length(paths: &[LitStr], extractor: &Type) -> Result<()> {
    let Some(length) = path_tuple_length(extractor) else {
        return Ok(());
    };
    for path in paths {
        let written = path.value();
        let count = parameter_count(&written);
        if count != length {
            return Err(Error::new_spanned(
                extractor,
                format!(
                    "`Path` reads {}, but `{written}` has {}; take one value for each `{{name}}` of the path",
                    counted(length, "value"),
                    counted(count, "parameter"),
                ),
            ));
        }
    }
    Ok(())
}

/// The same for a route of a controller, whose path follows the prefix of the
/// controller. The prefix may have parameters too, and a router that nests
/// the controller may add more, so only a tuple with fewer values than the
/// prefix and the route path have together is certainly wrong. The prefix is
/// known only to the compiler, so that part is a constant that fails.
pub(crate) fn check_controller_path_parameters(
    prefix: &TokenStream,
    path: &LitStr,
    extractors: &[&Type],
) -> Result<TokenStream> {
    let Some((extractor, length)) = extractors
        .iter()
        .find(|ty| is_path_extractor(ty))
        .and_then(|ty| Some((*ty, path_tuple_length(ty)?)))
    else {
        return Ok(TokenStream::new());
    };
    let written = path.value();
    let count = parameter_count(&written);
    if count > length {
        return Err(Error::new_spanned(
            extractor,
            format!(
                "`Path` reads {}, but `{written}` has {}; take one value for each `{{name}}` of the path and of the controller",
                counted(length, "value"),
                counted(count, "parameter"),
            ),
        ));
    }
    // The route path has `count` parameters; the prefix may have the rest.
    let remaining = length - count;
    let message = scafra_build::with_code(
        "SCF0211",
        format!(
            "`Path` reads {}, but the path of the controller and `{written}` have more parameters; take one value for each `{{name}}` of both",
            counted(length, "value"),
        ),
    );
    Ok(quote_spanned! {extractor.span()=>
        #[allow(clippy::all)]
        const _: () = {
            const PREFIX: &[u8] = #prefix.as_bytes();
            let mut parameters = 0usize;
            let mut index = 0usize;
            while index < PREFIX.len() {
                if PREFIX[index] == b'{' {
                    if index + 1 < PREFIX.len() && PREFIX[index + 1] == b'{' {
                        index += 1;
                    } else {
                        parameters += 1;
                    }
                }
                index += 1;
            }
            if parameters > #remaining {
                ::core::panic!("{}", #message);
            }
        };
    })
}

/// The number of values of `Path<(A, B)>`. A struct or a single value does
/// not say how many parameters it reads, so it is left to Axum.
fn path_tuple_length(ty: &Type) -> Option<usize> {
    let segment = last_segment(ty).filter(|_| is_path_extractor(ty))?;
    let mut inner = first_type_argument(segment)?;
    while let Type::Group(group) = inner {
        inner = &group.elem;
    }
    match inner {
        Type::Tuple(tuple) if !tuple.elems.is_empty() => Some(tuple.elems.len()),
        _ => None,
    }
}

/// `{name}` and `{*rest}` are parameters, as Axum reads them; `{{` is a brace.
fn parameter_count(path: &str) -> usize {
    let mut count = 0;
    let mut characters = path.chars().peekable();
    while let Some(character) = characters.next() {
        if character == '{' {
            if characters.peek() == Some(&'{') {
                characters.next();
            } else {
                count += 1;
            }
        }
    }
    count
}

fn counted(count: usize, noun: &str) -> String {
    if count == 1 {
        format!("1 {noun}")
    } else {
        format!("{count} {noun}s")
    }
}

/// `impl Trait` and `Self` cannot be written outside the function.
fn can_describe(ty: &Type) -> bool {
    fn allowed(tokens: TokenStream) -> bool {
        tokens.into_iter().all(|token| match token {
            proc_macro2::TokenTree::Ident(ident) => ident != "impl" && ident != "Self",
            proc_macro2::TokenTree::Group(group) => allowed(group.stream()),
            _ => true,
        })
    }
    allowed(quote!(#ty))
}

#[derive(Default)]
pub(crate) struct RoutePolicyArgs {
    explicit_mode: Option<RoutePolicyMode>,
    role_groups: Vec<Vec<LitStr>>,
    required_scopes: Vec<LitStr>,
    /// The name of the first attribute that needs a logged-in user.
    secured: Option<Span>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RoutePolicyMode {
    Public,
    Protected,
}

impl Parse for RoleNames {
    fn parse(input: ParseStream<'_>) -> Result<Self> {
        let names = Punctuated::<LitStr, Token![,]>::parse_terminated(input)?;
        if names.is_empty() {
            return Err(Error::new(input.span(), "at least one name is required"));
        }
        for name in &names {
            if name.value().trim().is_empty()
                || name.value().bytes().any(|byte| byte.is_ascii_whitespace())
            {
                return Err(Error::new_spanned(
                    name,
                    "role and scope names must be non-empty and contain no whitespace",
                ));
            }
        }
        Ok(Self(names.into_iter().collect()))
    }
}

struct RoleNames(Vec<LitStr>);

fn parse_route_policy(attributes: &[Attribute]) -> Result<RoutePolicyArgs> {
    let mut policy = RoutePolicyArgs::default();
    for attribute in attributes
        .iter()
        .filter(|attribute| is_policy_attribute(attribute))
    {
        if is(attribute, "public") {
            if !matches!(attribute.meta, Meta::Path(_)) {
                return Err(Error::new_spanned(attribute, "`public` takes no arguments"));
            }
            policy.set_mode(RoutePolicyMode::Public, attribute)?;
        } else if is(attribute, "authenticated") {
            if !matches!(attribute.meta, Meta::Path(_)) {
                return Err(Error::new_spanned(
                    attribute,
                    "`authenticated` takes no arguments",
                ));
            }
            policy.set_mode(RoutePolicyMode::Protected, attribute)?;
            policy.secure(attribute);
        } else if is(attribute, "roles") {
            policy.secure(attribute);
            policy
                .role_groups
                .push(attribute.parse_args::<RoleNames>()?.0);
        } else if is(attribute, "scopes") {
            policy.secure(attribute);
            policy
                .required_scopes
                .extend(attribute.parse_args::<RoleNames>()?.0);
        }
    }
    policy.finish()?;
    Ok(policy)
}

impl RoutePolicyArgs {
    fn secure(&mut self, attribute: &Attribute) {
        self.secured.get_or_insert_with(|| attribute.path().span());
    }

    /// Stops the build when the route needs a logged-in user and the
    /// application has no `security` feature. The router would refuse to
    /// start otherwise.
    pub(crate) fn require_security(&self) -> TokenStream {
        match &self.secured {
            Some(span) => require_security(*span),
            None => quote!(),
        }
    }

    fn set_mode(&mut self, mode: RoutePolicyMode, attribute: &Attribute) -> Result<()> {
        if self.explicit_mode.replace(mode).is_some() {
            return Err(Error::new_spanned(
                attribute,
                "route policy may declare `public` or `authenticated` only once",
            ));
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<()> {
        let has_requirements = !self.role_groups.is_empty() || !self.required_scopes.is_empty();
        if self.explicit_mode == Some(RoutePolicyMode::Public) && has_requirements {
            return Err(Error::new(
                Span::call_site(),
                "a public route cannot also require roles or scopes; remove `#[public]` or the roles",
            ));
        }
        if has_requirements && self.explicit_mode.is_none() {
            self.explicit_mode = Some(RoutePolicyMode::Protected);
        }
        Ok(())
    }

    pub(crate) fn to_tokens(&self) -> TokenStream {
        let mode = match self.explicit_mode {
            None => quote!(::scafra::web::AuthorizationMode::Inherit),
            Some(RoutePolicyMode::Public) => quote!(::scafra::web::AuthorizationMode::Public),
            Some(RoutePolicyMode::Protected) => {
                quote!(::scafra::web::AuthorizationMode::Protected)
            }
        };
        let role_groups = self.role_groups.iter().map(|group| quote!(&[#(#group),*]));
        let scopes = &self.required_scopes;
        quote! {
            ::scafra::web::AuthorizationPolicy {
                mode: #mode,
                role_groups: &[#(#role_groups),*],
                required_scopes: &[#(#scopes),*],
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parameters_are_counted_as_axum_reads_them() {
        assert_eq!(parameter_count("/orders"), 0);
        assert_eq!(parameter_count("/orders/{id}/lines/{line}"), 2);
        assert_eq!(parameter_count("/files/{name}/{*rest}"), 2);
        assert_eq!(parameter_count("/{{literal}}/{id}"), 1);
    }

    #[test]
    fn only_a_tuple_in_path_says_how_many_values_it_reads() {
        let length = |ty: &str| path_tuple_length(&syn::parse_str(ty).unwrap());
        assert_eq!(length("Path<(u64, String)>"), Some(2));
        assert_eq!(length("axum::extract::Path<(u64,)>"), Some(1));
        assert_eq!(length("Path<u64>"), None);
        assert_eq!(length("Path<OrderLine>"), None);
        assert_eq!(length("Path<()>"), None);
        assert_eq!(length("Query<(u64, u64)>"), None);
    }
}
