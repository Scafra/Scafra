//! Routes, routers and lifecycle functions written as ordinary functions.
//!
//! The function itself is not changed. A hidden companion takes the values
//! from the graph as one tuple and calls it.

use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::{Error, FnArg, ItemFn, LitStr, Result, Type};

use crate::{
    parse::take_argument_qualifiers,
    route::{
        describe, is_route_option, register_version, replaceable, route_method, Route,
        RouteAttributes,
    },
};

pub(crate) fn argument_types(input: &ItemFn) -> Result<Vec<Type>> {
    input
        .sig
        .inputs
        .iter()
        .map(|argument| match argument {
            FnArg::Typed(argument) => Ok((*argument.ty).clone()),
            FnArg::Receiver(receiver) => Err(Error::new_spanned(
                receiver,
                "use `#[routes]` on the impl block of a controller for methods",
            )),
        })
        .collect()
}

/// The arguments of a function that gets nothing but components.
fn component_types(input: &ItemFn) -> Result<Vec<Type>> {
    let types = argument_types(input)?;
    match types.iter().find(|ty| matches!(ty, Type::Reference(_))) {
        Some(reference) => Err(Error::new_spanned(
            reference,
            "an argument is a component, such as `Arc<Prices>`, or settings, such as `Settings<ShopSettings>`",
        )),
        None => Ok(types),
    }
}

pub(crate) fn require_plain_function(input: &ItemFn, name: &str) -> Result<()> {
    if input.sig.generics.params.is_empty() {
        Ok(())
    } else {
        Err(Error::new_spanned(
            &input.sig.generics,
            format!("a `#[{name}]` function cannot be generic"),
        ))
    }
}

pub(crate) fn expand_route(
    method: &str,
    attr: TokenStream,
    item: TokenStream,
) -> Result<TokenStream> {
    let Ok(mut input) = syn::parse2::<ItemFn>(item.clone()) else {
        // A method in an impl block without `#[routes]`.
        return Err(Error::new_spanned(
            item,
            format!("`#[{method}]` needs an async function, or a method in an impl block with `#[routes]`"),
        ));
    };
    if input
        .sig
        .inputs
        .iter()
        .any(|argument| matches!(argument, FnArg::Receiver(_)))
    {
        return Err(Error::new_spanned(
            &input.sig,
            "add `#[routes]` to the impl block of the controller",
        ));
    }
    require_plain_function(&input, method)?;
    if input.sig.asyncness.is_none() {
        return Err(Error::new_spanned(
            input.sig.fn_token,
            "route handlers must be async functions",
        ));
    }
    let first = Route::new(method, syn::parse2::<LitStr>(attr)?)?;
    let mut attributes = RouteAttributes::take(&mut input.attrs)?;
    attributes.routes.insert(0, first);
    let is_injected = input.sig.inputs.iter().map(|argument| {
        matches!(argument, FnArg::Typed(argument) if scafra_build::is_injected_in_route(argument))
    });
    let is_injected = is_injected.collect::<Vec<_>>();
    let qualifiers = take_argument_qualifiers(&mut input.sig)?;

    let name = &input.sig.ident;
    let register = format_ident!("__scafra_route_{name}");
    let metadata = format_ident!("__scafra_metadata_{name}");
    let types = argument_types(&input)?;
    let names = (0..types.len())
        .map(|index| format_ident!("argument_{index}"))
        .collect::<Vec<_>>();
    let mut injected = Vec::new();
    let mut extracted = Vec::new();
    for (argument, is_injected) in names.iter().zip(&types).zip(is_injected) {
        if is_injected {
            injected.push(argument);
        } else {
            extracted.push(argument);
        }
    }
    let injected_names = injected.iter().map(|(name, _)| *name).collect::<Vec<_>>();
    let injected_types = injected.iter().map(|(_, ty)| *ty);
    let extracted_names = extracted.iter().map(|(name, _)| *name);
    let extracted_types = extracted.iter().map(|(_, ty)| *ty).collect::<Vec<_>>();
    crate::route::check_extractor_order(&extracted_types)?;
    let controller = quote!(concat!(module_path!(), "::", stringify!(#name)));
    let prefix = quote!("");
    let policy = attributes.policy.to_tokens();
    let require_security = attributes.policy.require_security();
    let layers = attributes
        .layers
        .iter()
        .rev()
        .map(|layer| quote!(.layer::<_, ::std::convert::Infallible>(#layer)))
        .collect::<Vec<_>>();
    let mut registrations = Vec::new();
    let mut routes = Vec::new();
    let mut policies = Vec::new();
    let mut descriptions = Vec::new();
    // A route without a version is registered once.
    let versions = if attributes.versions.is_empty() {
        &[0][..]
    } else {
        &attributes.versions
    };
    let paths = attributes
        .routes
        .iter()
        .flat_map(|route| {
            versions
                .iter()
                .map(move |version| route.in_version(*version).path)
        })
        .collect::<Vec<_>>();
    crate::route::check_path_parameters(&paths, &extracted_types)?;
    for (written, version) in attributes
        .routes
        .iter()
        .flat_map(|route| versions.iter().map(move |version| (route, *version)))
    {
        let route = &written.in_version(version);
        let path = &route.path;
        let http_method = route.method_literal();
        let function = route.method_ident();
        let authorization = quote! {
            ::scafra::web::RouteAuthorizationMetadata {
                controller: #controller,
                method: #http_method,
                prefix: #prefix,
                path: #path,
                controller_policy: ::scafra::web::AuthorizationPolicy::inherit(),
                route_policy: #policy,
            }
        };
        registrations.push(quote! {
            router = router.route(
                &::scafra::web::join_paths(#prefix, #path),
                ::scafra::web::axum::routing::#function(handler.clone())
                    #(#layers)*
                    .layer::<_, ::std::convert::Infallible>(
                        ::scafra::web::__private::route_guard(#authorization)
                    ),
            );
        });
        routes.push(quote! {
            ::scafra::web::RouteMetadata {
                controller: #controller,
                method: #http_method,
                prefix: #prefix,
                path: #path,
            }
        });
        policies.push(authorization);
        if let Some(limits) = &attributes.limits {
            descriptions.push(limits.register(&controller, route, &prefix));
        }
        if version != 0 {
            descriptions.push(register_version(
                &controller,
                route,
                &prefix,
                (&prefix, &written.path),
                &quote!(#version),
            ));
        }
        descriptions.push(describe(
            &controller,
            &prefix,
            route,
            &attributes.documentation,
            &extracted_types,
            &input.sig,
        ));
    }
    let call = crate::route::require_answer(
        &replaceable(&quote!(#name(#(#names),*)), &names),
        &input.sig.output,
    );
    Ok(quote! {
        ::scafra::__scafra_require_web! {
        #[allow(clippy::too_many_arguments)]
        #input
        #qualifiers
        #require_security

        #[doc(hidden)]
        #[allow(private_interfaces, non_snake_case, dead_code, clippy::all)]
        pub(crate) fn #register(
            mut router: ::scafra::web::axum::Router,
            (#(#injected_names,)*): (#(#injected_types,)*),
        ) -> ::scafra::web::axum::Router {
            let handler = move |#(#extracted_names: #extracted_types),*| {
                #(let #injected_names = ::core::clone::Clone::clone(&#injected_names);)*
                async move { #call }
            };
            #(#registrations)*
            router
        }

        #[doc(hidden)]
        #[allow(non_snake_case, dead_code)]
        pub(crate) fn #metadata() -> &'static [::scafra::web::RouteMetadata] {
            &[#(#routes),*]
        }

        ::scafra::web::__private::inventory::submit! {
            ::scafra::web::ControllerAuthorizationRegistration {
                controller: #controller,
                routes: &[#(#policies),*],
            }
        }

        #(#descriptions)*
        }
    })
}

/// `#[roles]`, `#[scopes]`, `#[public]`, `#[authenticated]` and `#[layer]`
/// written above the route attribute. They move below it, where the route
/// attribute reads them.
pub(crate) fn expand_route_option(
    name: &str,
    attr: TokenStream,
    item: TokenStream,
) -> Result<TokenStream> {
    let mut input = syn::parse2::<ItemFn>(item).map_err(|error| {
        Error::new(
            error.span(),
            format!("`#[{name}]` belongs on a route function"),
        )
    })?;
    if !input
        .attrs
        .iter()
        .any(|attribute| route_method(attribute).is_some())
    {
        return Err(Error::new_spanned(
            &input.sig,
            format!("`#[{name}]` needs a route such as `#[get(\"/\")]` on the same function"),
        ));
    }
    let ident = format_ident!("{name}");
    let attribute = if attr.is_empty() {
        syn::parse_quote!(#[#ident])
    } else {
        syn::parse_quote!(#[#ident(#attr)])
    };
    // Keep the order the attributes are written in.
    let position = input
        .attrs
        .iter()
        .position(is_route_option)
        .unwrap_or(input.attrs.len());
    let route = input
        .attrs
        .iter()
        .position(|attribute| route_method(attribute).is_some())
        .map_or(0, |index| index + 1);
    input.attrs.insert(position.max(route), attribute);
    Ok(quote!(#input))
}

/// `#[router] fn files(service: Arc<Files>) -> axum::Router`
pub(crate) fn expand_router(attr: TokenStream, item: TokenStream) -> Result<TokenStream> {
    if !attr.is_empty() {
        return Err(Error::new_spanned(attr, "`#[router]` takes no arguments"));
    }
    let mut input = syn::parse2::<ItemFn>(item)?;
    require_plain_function(&input, "router")?;
    if input.sig.asyncness.is_some() {
        return Err(Error::new_spanned(
            input.sig.asyncness,
            "a `#[router]` function cannot be async; use `#[on_start]` for async work",
        ));
    }
    let qualifiers = take_argument_qualifiers(&mut input.sig)?;
    let name = &input.sig.ident;
    let companion = format_ident!("__scafra_router_{name}");
    let types = argument_types(&input)?;
    let names = (0..types.len())
        .map(|index| format_ident!("argument_{index}"))
        .collect::<Vec<_>>();
    Ok(quote! {
        ::scafra::__scafra_require_web! {
        #input
        #qualifiers

        #[doc(hidden)]
        #[allow(private_interfaces, non_snake_case, dead_code)]
        pub(crate) fn #companion(
            (#(#names,)*): (#(#types,)*),
        ) -> ::scafra::web::axum::Router {
            #name(#(#names),*)
        }
        }
    })
}

/// `#[on_start]`, `#[on_ready]` and `#[on_shutdown]`.
pub(crate) fn expand_hook(kind: &str, attr: TokenStream, item: TokenStream) -> Result<TokenStream> {
    let options = scafra_build::ComponentOptions::parse(attr.clone())?;
    let expected = scafra_build::ComponentOptions {
        order: options.order,
        when: options.when.clone(),
        ..Default::default()
    };
    if options != expected {
        return Err(Error::new_spanned(
            attr,
            format!("expected `#[{kind}(order = 10)]` or `#[{kind}(when = \"jobs.enabled\")]`"),
        ));
    }
    let mut input = syn::parse2::<ItemFn>(item)?;
    require_plain_function(&input, kind)?;
    let wait = input.sig.asyncness.map(|_| quote!(.await));
    let qualifiers = take_argument_qualifiers(&mut input.sig)?;
    let name = &input.sig.ident;
    let companion = format_ident!("__scafra_hook_{name}");
    let types = component_types(&input)?;
    let names = (0..types.len())
        .map(|index| format_ident!("argument_{index}"))
        .collect::<Vec<_>>();
    Ok(quote! {
        #input
        #qualifiers

        #[doc(hidden)]
        #[allow(private_interfaces, non_snake_case, dead_code)]
        pub(crate) fn #companion(
            (#(#names,)*): (#(#types,)*),
        ) -> ::scafra::core::HookFuture {
            ::scafra::core::__private::boxed_hook(async move {
                ::scafra::core::__private::HookOutput::into_hook_result(#name(#(#names),*) #wait)
            })
        }
    })
}

/// `#[on_event]`. The first argument is a reference to the event.
pub(crate) fn expand_listener(attr: TokenStream, item: TokenStream) -> Result<TokenStream> {
    let options = scafra_build::EventOptions::parse(attr)?;
    let mut input = syn::parse2::<ItemFn>(item)?;
    require_plain_function(&input, "on_event")?;
    if input.sig.asyncness.is_none() {
        return Err(Error::new_spanned(
            input.sig.fn_token,
            "an `#[on_event]` function must be async",
        ));
    }
    let qualifiers = take_argument_qualifiers(&mut input.sig)?;
    let types = argument_types(&input)?;
    let Some((Type::Reference(event), others)) = types.split_first() else {
        return Err(Error::new_spanned(
            &input.sig,
            "the first argument is the event, for example `event: &OrderPlaced`",
        ));
    };
    let event = &event.elem;
    let phase = if options.background {
        quote!(Background)
    } else if options.after_commit {
        quote!(AfterCommit)
    } else {
        quote!(Now)
    };
    let name = &input.sig.ident;
    let companion = format_ident!("__scafra_listener_{name}");
    let names = (0..others.len())
        .map(|index| format_ident!("argument_{index}"))
        .collect::<Vec<_>>();
    Ok(quote! {
        ::scafra::__scafra_require_worker! {
        #input
        #qualifiers

        #[doc(hidden)]
        #[allow(private_interfaces, non_snake_case, dead_code)]
        pub(crate) fn #companion(
            name: &'static str,
            (#(#names,)*): (#(#others,)*),
        ) -> ::scafra::events::Listener {
            ::scafra::events::Listener::new(
                name,
                ::scafra::events::Phase::#phase,
                move |event: ::std::sync::Arc<#event>| {
                    #(let #names = ::core::clone::Clone::clone(&#names);)*
                    ::scafra::core::__private::boxed_hook(async move {
                        ::scafra::core::__private::HookOutput::into_hook_result(
                            #name(&*event #(, #names)*).await,
                        )
                    })
                },
            )
        }
        }
    })
}

/// `#[scheduled]`.
pub(crate) fn expand_scheduled(attr: TokenStream, item: TokenStream) -> Result<TokenStream> {
    let options = scafra_build::ScheduledOptions::parse(attr)?;
    let mut input = syn::parse2::<ItemFn>(item)?;
    require_plain_function(&input, "scheduled")?;
    if input.sig.asyncness.is_none() {
        return Err(Error::new_spanned(
            input.sig.fn_token,
            "a `#[scheduled]` function must be async",
        ));
    }
    let schedule = if let Some(cron) = &options.cron {
        #[cfg(feature = "jobs")]
        {
            use scafra_plan::{Schedule, ScheduleError};
            let timezone = options.timezone.as_ref().map(LitStr::value);
            Schedule::cron(&cron.value(), timezone.as_deref().unwrap_or("UTC")).map_err(
                |error| {
                    let text = error.to_string();
                    match (&error, &options.timezone) {
                        (ScheduleError::TimeZone(_), Some(timezone)) => {
                            Error::new(timezone.span(), text)
                        }
                        _ => Error::new(
                            cron.span(),
                            format!(
                                "{}\nwrite minute, hour, day, month and weekday, for example `cron = \"0 3 * * *\"` for every night at three",
                                text.trim_end_matches('.')
                            ),
                        ),
                    }
                },
            )?;
        }
        let timezone = match &options.timezone {
            Some(timezone) => quote!(::core::option::Option::Some(#timezone)),
            None => quote!(::core::option::Option::None),
        };
        quote!(Cron(#cron, #timezone))
    } else {
        let (kind, value) = match (&options.every, &options.delay) {
            (Some(every), _) => ("Every", every),
            (_, Some(delay)) => ("After", delay),
            _ => return Err(Error::new_spanned(&input.sig, "the schedule is missing")),
        };
        let milliseconds = crate::parse::milliseconds(value)?;
        if milliseconds < 1_000 {
            return Err(Error::new_spanned(value, "the shortest time is one second"));
        }
        let kind = format_ident!("{kind}");
        quote!(#kind(#milliseconds))
    };
    let variant = |word: &Option<syn::Ident>, default: &str| {
        let word = word
            .as_ref()
            .map_or(default.to_owned(), ToString::to_string);
        let (first, rest) = word.split_at(1);
        format_ident!("{}{rest}", first.to_uppercase())
    };
    let overlap = variant(&options.overlap, "skip");
    let missed = variant(&options.missed, "once");
    let qualifiers = take_argument_qualifiers(&mut input.sig)?;
    let name = &input.sig.ident;
    let job_name = options
        .name
        .as_ref()
        .map_or(name.to_string(), LitStr::value);
    let companion = format_ident!("__scafra_handler_{name}");
    let types = argument_types(&input)?;
    let names = (0..types.len())
        .map(|index| format_ident!("argument_{index}"))
        .collect::<Vec<_>>();
    let (lock_name, lock_type, lock) = if options.lock {
        (
            quote!(lock,),
            quote!(::std::sync::Arc<dyn ::scafra::jobs::JobLock>,),
            quote!(::core::option::Option::Some(lock)),
        )
    } else {
        Default::default()
    };
    let lock = if options.lock {
        lock
    } else {
        quote!(::core::option::Option::None)
    };
    Ok(quote! {
        ::scafra::__scafra_require_jobs! {
        #input
        #qualifiers

        #[doc(hidden)]
        #[allow(private_interfaces, non_snake_case, dead_code)]
        pub(crate) fn #companion(
            _name: &'static str,
            (jobs, #lock_name #(#names,)*): (::scafra::jobs::Jobs, #lock_type #(#types,)*),
        ) {
            jobs.register(
                ::scafra::jobs::Function {
                    name: #job_name,
                    schedule: ::scafra::jobs::Written::#schedule,
                    overlap: ::scafra::jobs::Overlap::#overlap,
                    missed: ::scafra::jobs::Missed::#missed,
                    lock: #lock,
                },
                move || {
                    #(let #names = ::core::clone::Clone::clone(&#names);)*
                    ::scafra::core::__private::boxed_hook(async move {
                        ::scafra::core::__private::HookOutput::into_hook_result(
                            #name(#(#names),*).await,
                        )
                    })
                },
            );
        }
        }
    })
}

/// `#[job]`. The first argument is a reference to the work.
pub(crate) fn expand_job(attr: TokenStream, item: TokenStream) -> Result<TokenStream> {
    let options = scafra_build::JobOptions::parse(attr)?;
    let mut input = syn::parse2::<ItemFn>(item)?;
    require_plain_function(&input, "job")?;
    if input.sig.asyncness.is_none() {
        return Err(Error::new_spanned(
            input.sig.fn_token,
            "a `#[job]` function must be async",
        ));
    }
    let qualifiers = take_argument_qualifiers(&mut input.sig)?;
    let types = argument_types(&input)?;
    let Some((Type::Reference(job), others)) = types.split_first() else {
        return Err(Error::new_spanned(
            &input.sig,
            "the first argument is the work, for example `report: &MakeReport`",
        ));
    };
    let job = &job.elem;
    let name = &input.sig.ident;
    let job_name = options
        .name
        .as_ref()
        .map_or(name.to_string(), LitStr::value);
    let option = |value: Option<TokenStream>| match value {
        Some(value) => quote!(::core::option::Option::Some(#value)),
        None => quote!(::core::option::Option::None),
    };
    let retries = option(options.retries.map(|retries| quote!(#retries)));
    let concurrency = option(options.concurrency.map(|limit| quote!(#limit)));
    let timeout = match &options.timeout {
        Some(timeout) => {
            let milliseconds = crate::parse::milliseconds(timeout)?;
            option(Some(
                quote!(::core::time::Duration::from_millis(#milliseconds)),
            ))
        }
        None => option(None),
    };
    let companion = format_ident!("__scafra_handler_{name}");
    let names = (0..others.len())
        .map(|index| format_ident!("argument_{index}"))
        .collect::<Vec<_>>();
    Ok(quote! {
        ::scafra::__scafra_require_queue! {
        #input
        #qualifiers

        impl ::scafra::jobs::QueuedJob for #job {
            const NAME: &'static str = #job_name;
        }

        #[doc(hidden)]
        #[allow(private_interfaces, non_snake_case, dead_code)]
        pub(crate) fn #companion(
            _name: &'static str,
            (queue, #(#names,)*): (::scafra::queue::JobQueue, #(#others,)*),
        ) {
            queue.register::<#job>(
                ::scafra::jobs::QueueSpec {
                    retries: #retries,
                    concurrency: #concurrency,
                    timeout: #timeout,
                },
                move |job: ::std::sync::Arc<#job>| {
                    #(let #names = ::core::clone::Clone::clone(&#names);)*
                    ::scafra::core::__private::boxed_hook(async move {
                        ::scafra::core::__private::HookOutput::into_hook_result(
                            #name(&*job #(, #names)*).await,
                        )
                    })
                },
            );
        }
        }
    })
}

/// `#[timed]` and `#[counted]` on a function or a method.
pub(crate) fn expand_measured(
    kind: &str,
    attr: TokenStream,
    item: TokenStream,
) -> Result<TokenStream> {
    let mut input = syn::parse2::<syn::ImplItemFn>(item)?;
    if let Some(token) = &input.sig.constness {
        return Err(Error::new_spanned(
            token,
            "a const function cannot be measured",
        ));
    }
    let name = if attr.is_empty() {
        LitStr::new(
            if kind == "timed" {
                "app.function.duration"
            } else {
                "app.function.calls"
            },
            proc_macro2::Span::call_site(),
        )
    } else {
        let name = syn::parse2::<LitStr>(attr)?;
        let text = name.value();
        let is_name = text.starts_with(|first: char| first.is_ascii_lowercase())
            && text.bytes().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'_')
            });
        if !is_name {
            return Err(Error::new_spanned(
                name,
                "the name of a measurement has small letters, digits, `.` and `_`, as in `shop.import.duration`",
            ));
        }
        name
    };
    let function = input.sig.ident.to_string();
    let kind = format_ident!("{kind}");
    let block = &input.block;
    let ty = match &input.sig.output {
        syn::ReturnType::Default => quote!(()),
        syn::ReturnType::Type(_, ty) => quote!(#ty),
    };
    // A type such as `impl IntoResponse` has no name here.
    let is_named = !ty.to_string().split_whitespace().any(|word| word == "impl");
    let hint = is_named.then(|| quote!(: #ty));
    let typed = is_named.then(|| quote!(::<#ty, _>));
    let returns_result = matches!(
        &input.sig.output,
        syn::ReturnType::Type(_, ty) if matches!(ty.as_ref(), Type::Path(path)
            if path.path.segments.last().is_some_and(|segment| segment.ident.to_string().ends_with("Result")))
    );
    let succeeded = if returns_result {
        quote!(result.is_ok())
    } else {
        quote!(true)
    };
    let work = if input.sig.asyncness.is_some() {
        quote!(::scafra::measure::returning #typed(async #block).await)
    } else {
        quote!((|| #block)())
    };
    input.block = syn::parse_quote!({
        let call = ::scafra::measure::Call::#kind(
            #name,
            ::core::concat!(::core::module_path!(), "::", #function),
        );
        #[allow(clippy::redundant_closure_call, clippy::let_unit_value)]
        let result #hint = #work;
        call.finish(#succeeded);
        result
    });
    Ok(quote!(#input))
}

/// `#[derive(Labels)]`.
pub(crate) fn expand_labels(input: syn::DeriveInput) -> Result<TokenStream> {
    crate::parse::reject_generics(&input.generics)?;
    let name = &input.ident;
    match &input.data {
        syn::Data::Enum(data) => {
            let mut arms = Vec::new();
            for variant in &data.variants {
                if !matches!(variant.fields, syn::Fields::Unit) {
                    return Err(Error::new_spanned(
                        variant,
                        "a label cannot hold a value, because each value would be a new series",
                    ));
                }
                let ident = &variant.ident;
                let text = snake_case(&ident.to_string());
                arms.push(quote!(Self::#ident => #text,));
            }
            if arms.is_empty() {
                return Err(Error::new_spanned(name, "a label needs at least one value"));
            }
            let own = snake_case(&name.to_string());
            Ok(quote! {
                impl ::scafra::measure::LabelValue for #name {
                    fn label(&self) -> &'static str {
                        match self { #(#arms)* }
                    }
                }

                impl ::scafra::measure::Labels for #name {
                    fn labels(&self) -> ::std::vec::Vec<(&'static str, &'static str)> {
                        ::std::vec![(#own, ::scafra::measure::LabelValue::label(self))]
                    }
                }
            })
        }
        syn::Data::Struct(syn::DataStruct {
            fields: syn::Fields::Named(fields),
            ..
        }) => {
            let labels = fields.named.iter().filter_map(|field| {
                let ident = field.ident.as_ref()?;
                let text = ident.to_string();
                let text = text.trim_start_matches("r#");
                let ty = &field.ty;
                Some(quote!((#text, <#ty as ::scafra::measure::LabelValue>::label(&self.#ident))))
            });
            Ok(quote! {
                impl ::scafra::measure::Labels for #name {
                    fn labels(&self) -> ::std::vec::Vec<(&'static str, &'static str)> {
                        ::std::vec![#(#labels),*]
                    }
                }
            })
        }
        _ => Err(Error::new_spanned(
            name,
            "labels are a struct with named fields, or an enum",
        )),
    }
}

pub(crate) fn snake_case(name: &str) -> String {
    let mut text = String::new();
    for (index, letter) in name.chars().enumerate() {
        if letter.is_uppercase() && index > 0 {
            text.push('_');
        }
        text.extend(letter.to_lowercase());
    }
    text
}

/// `#[authorize]` on a function or method.
pub(crate) fn expand_authorize(attr: TokenStream, item: TokenStream) -> Result<TokenStream> {
    let mut input = syn::parse2::<syn::ImplItemFn>(item)?;
    let rule = syn::parse2::<syn::Expr>(attr)?;
    let (call, is_async) = match &rule {
        syn::Expr::Await(call) => (&*call.base, true),
        call => (call, false),
    };
    let (path, arguments) =
        match call {
            syn::Expr::Path(path) => (path, Vec::new()),
            syn::Expr::Call(call) => match &*call.func {
                syn::Expr::Path(path) => (path, call.args.iter().collect()),
                other => return Err(Error::new_spanned(other, "name a function here")),
            },
            other => return Err(Error::new_spanned(
                other,
                "write the rule as `can_edit(order)`, or `can_edit` when it only needs the user",
            )),
        };
    if is_async && input.sig.asyncness.is_none() {
        return Err(Error::new_spanned(
            &rule,
            "a rule that is async needs a function that is async",
        ));
    }
    if matches!(input.sig.output, syn::ReturnType::Default) {
        return Err(Error::new_spanned(
            &input.sig,
            "a function with `#[authorize]` must return a Result, whose error is made from `AccessDenied`",
        ));
    }
    let name = quote!(#path).to_string().replace(' ', "");
    let wait = is_async.then(|| quote!(.await));
    let block = &input.block;
    input.block = syn::parse_quote!({
        {
            let user = ::scafra::security::caller()?;
            let allowed: bool = #path(&user, #(&#arguments),*)#wait;
            ::scafra::security::allow(&user, #name, allowed)?;
        }
        #block
    });
    Ok(quote!(#input))
}

/// `#[transactional]` on an async function or method.
pub(crate) fn expand_transactional(attr: TokenStream, item: TokenStream) -> Result<TokenStream> {
    let TransactionalOptions { settings, nested } = TransactionalOptions::parse(attr)?;
    let mut input = syn::parse2::<syn::ImplItemFn>(item)?;
    if input.sig.asyncness.is_none() {
        return Err(Error::new_spanned(
            input.sig.fn_token,
            "a `#[transactional]` function must be async",
        ));
    }
    let returns_result = matches!(
        &input.sig.output,
        syn::ReturnType::Type(_, ty) if matches!(ty.as_ref(), Type::Path(path)
            if path.path.segments.last().is_some_and(|segment| segment.ident.to_string().ends_with("Result")))
    );
    if !returns_result {
        return Err(Error::new_spanned(
            &input.sig,
            "a `#[transactional]` function must return a Result: `Ok` commits and `Err` rolls back",
        ));
    }
    let block = &input.block;
    let output = &input.sig.output;
    let syn::ReturnType::Type(_, ty) = output else {
        return Err(Error::new_spanned(&input.sig, "missing return type"));
    };
    let run = if nested {
        quote!(::scafra::data::nested)
    } else {
        quote!(::scafra::data::unit_of_work_with)
    };
    let settings = (!nested).then(|| quote!(::scafra::data::TransactionOptions::new() #settings,));
    input.block = syn::parse_quote!({
        #run(#settings async move {
            let __scafra_result: #ty = async move #block.await;
            __scafra_result
        })
        .await
    });
    Ok(quote!(#input))
}

/// `#[transactional(read_only, isolation = serializable, timeout = "2s")]`.
#[derive(Default)]
struct TransactionalOptions {
    /// Calls on `TransactionOptions`.
    settings: TokenStream,
    nested: bool,
}

impl TransactionalOptions {
    fn parse(attr: TokenStream) -> Result<Self> {
        const EXPECTED: &str =
            "expected `read_only`, `isolation = serializable`, `timeout = \"2s\"` or `nested`";
        let metas = syn::parse::Parser::parse2(
            syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated,
            attr.clone(),
        )?;
        let mut options = Self::default();
        for meta in &metas {
            match meta {
                syn::Meta::Path(path) if path.is_ident("read_only") => {
                    options.settings.extend(quote!(.read_only()));
                }
                syn::Meta::Path(path) if path.is_ident("nested") => options.nested = true,
                syn::Meta::NameValue(option) if option.path.is_ident("isolation") => {
                    let value = &option.value;
                    let level = match quote!(#value).to_string().as_str() {
                        "read_committed" => quote!(ReadCommitted),
                        "repeatable_read" => quote!(RepeatableRead),
                        "serializable" => quote!(Serializable),
                        _ => return Err(Error::new_spanned(
                            value,
                            "`isolation` is `read_committed`, `repeatable_read` or `serializable`",
                        )),
                    };
                    options
                        .settings
                        .extend(quote!(.isolation(::scafra::data::Isolation::#level)));
                }
                syn::Meta::NameValue(option) if option.path.is_ident("timeout") => {
                    let milliseconds = crate::parse::milliseconds(&option.value)?;
                    options.settings.extend(
                        quote!(.timeout(::core::time::Duration::from_millis(#milliseconds))),
                    );
                }
                other => return Err(Error::new_spanned(other, EXPECTED)),
            }
        }
        if options.nested && metas.len() > 1 {
            return Err(Error::new_spanned(
                attr,
                "a nested part has the settings of the transaction it is in",
            ));
        }
        Ok(options)
    }
}

/// Keeps the item and checks that the marker type exists.
pub(crate) fn expand_qualifier(attr: TokenStream, item: TokenStream) -> Result<TokenStream> {
    let marker = syn::parse2::<syn::Path>(attr)?;
    let check = crate::parse::use_markers(&[marker]);
    Ok(quote!(#item #check))
}
