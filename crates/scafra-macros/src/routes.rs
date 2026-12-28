use proc_macro::TokenStream;
use quote::{format_ident, quote};
use syn::{Error, FnArg, ItemImpl, Result, Type};

use crate::route::{
    describe, is_route_option, register_version, replaceable, take_layers, typed_arguments,
    RouteAttributes,
};

pub(crate) fn expand_routes(
    attr: TokenStream,
    item: TokenStream,
) -> Result<proc_macro2::TokenStream> {
    let default_routes = if attr.is_empty() {
        false
    } else {
        let mode = syn::parse::<syn::Ident>(attr)?;
        if mode != "default" {
            return Err(Error::new_spanned(
                mode,
                "routes only accepts the `default` mode",
            ));
        }
        true
    };
    let mut input = syn::parse::<ItemImpl>(item)?;
    if input.trait_.is_some() {
        return Err(Error::new_spanned(
            &input.self_ty,
            "routes must be applied to an inherent impl block",
        ));
    }
    if !input.generics.params.is_empty() {
        return Err(Error::new_spanned(
            &input.generics,
            "routes currently requires a non-generic impl block",
        ));
    }

    let controller = match input.self_ty.as_ref() {
        Type::Path(path) => path
            .path
            .segments
            .last()
            .map(|segment| segment.ident.clone())
            .ok_or_else(|| {
                Error::new_spanned(&input.self_ty, "could not determine controller type")
            })?,
        _ => {
            return Err(Error::new_spanned(
                &input.self_ty,
                "routes requires a named controller type",
            ))
        }
    };

    let mut handlers = Vec::new();
    let mut registrations = Vec::new();
    let mut metadata = Vec::new();
    let mut authorization_metadata = Vec::new();
    let mut handler_index = 0usize;

    let shared_layers = take_layers(&mut input.attrs)?;
    let controller_name = quote!(stringify!(#controller));
    let written_prefix = quote!(<#controller as ::scafra::web::ControllerPrefix>::PREFIX);
    let mut descriptions = Vec::new();

    for impl_item in &mut input.items {
        let syn::ImplItem::Fn(method) = impl_item else {
            continue;
        };
        let has_scafra_attributes = method.attrs.iter().any(is_route_option);
        let attributes = RouteAttributes::take(&mut method.attrs)?;
        if attributes.routes.is_empty() {
            if has_scafra_attributes {
                return Err(Error::new_spanned(
                    method,
                    "authorization attributes must be attached to a route handler",
                ));
            }
            continue;
        }
        validate_handler_signature(method)?;
        let arguments = typed_arguments(&method.sig)?;
        let types = arguments.iter().map(|(_, ty)| *ty).collect::<Vec<_>>();
        crate::route::check_extractor_order(&types)?;
        // Generated names allow any pattern in the handler itself, for example
        // `Valid(order): Valid<Json<CreateOrder>>`.
        let names = (0..arguments.len())
            .map(|index| format_ident!("argument_{index}"))
            .collect::<Vec<_>>();
        let method_ident = &method.sig.ident;
        let output = &method.sig.output;
        let handler = format_ident!("__scafra_route_handler_{handler_index}");
        handler_index += 1;
        let all = std::iter::once(format_ident!("extension")).chain(names.clone());
        let call = crate::route::require_answer(
            &replaceable(
                &quote!(extension.0.#method_ident(#(#names),*)),
                &all.collect::<Vec<_>>(),
            ),
            output,
        );
        handlers.push(quote! {
            #[allow(clippy::too_many_arguments)]
            async fn #handler(
                extension: ::scafra::web::axum::extract::Extension<
                    ::std::sync::Arc<Self>
                >,
                #(#names: #types),*
            ) #output {
                #call
            }
        });

        let route_policy = attributes.policy.to_tokens();
        descriptions.push(attributes.policy.require_security());
        // The first layer in the source is the outermost, as in a list read
        // from the outside in.
        let layers = shared_layers
            .iter()
            .chain(&attributes.layers)
            .rev()
            .map(|layer| quote!(.layer::<_, ::std::convert::Infallible>(#layer)))
            .collect::<Vec<_>>();
        let versions = if attributes.versions.is_empty() {
            vec![quote!(<#controller as ::scafra::web::ControllerPrefix>::VERSION)]
        } else {
            attributes
                .versions
                .iter()
                .map(|version| quote!(#version))
                .collect()
        };
        for (route, version) in attributes
            .routes
            .iter()
            .flat_map(|route| versions.iter().map(move |version| (route, version)))
        {
            let prefix = quote! {
                ::scafra::web::__versioned_prefix!(#written_prefix, #version)
            };
            let routing_function = route.method_ident();
            let path_literal = &route.path;
            descriptions.push(crate::route::check_controller_path_parameters(
                &prefix,
                path_literal,
                &types,
            )?);
            let http_method_literal = route.method_literal();
            let authorization = quote! {
                ::scafra::web::RouteAuthorizationMetadata {
                    controller: #controller_name,
                    method: #http_method_literal,
                    prefix: #prefix,
                    path: #path_literal,
                    controller_policy: <#controller as ::scafra::web::ControllerPrefix>::AUTHORIZATION_POLICY,
                    route_policy: #route_policy,
                }
            };
            registrations.push(quote! {
                let path = ::scafra::web::join_paths(#prefix, #path_literal);
                router = router.route(
                    &path,
                    ::scafra::web::axum::routing::#routing_function(Self::#handler)
                        #(#layers)*
                        .layer::<_, ::std::convert::Infallible>((
                            ::scafra::web::axum::Extension(controller.clone()),
                            ::scafra::web::__private::route_guard(#authorization),
                        )),
                );
            });
            metadata.push(quote! {
                ::scafra::web::RouteMetadata {
                    controller: #controller_name,
                    method: #http_method_literal,
                    prefix: #prefix,
                    path: #path_literal,
                }
            });
            authorization_metadata.push(authorization);
            if let Some(limits) = &attributes.limits {
                descriptions.push(limits.register(&controller_name, route, &prefix));
            }
            descriptions.push(register_version(
                &controller_name,
                route,
                &prefix,
                (&written_prefix, path_literal),
                version,
            ));
            descriptions.push(describe(
                &controller_name,
                &prefix,
                route,
                &attributes.documentation,
                &types,
                &method.sig,
            ));
        }
    }

    let metadata_ident = format_ident!("__SCAFRA_{}_ROUTES", controller);
    let authorization_metadata_ident = format_ident!("__SCAFRA_{}_AUTHORIZATION", controller);
    let register_ident = format_ident!("__scafra_register_default_{}", controller);
    let default_registration = if default_routes {
        quote!(<#controller as ::scafra::web::ControllerRoutes>::register_routes(router))
    } else {
        quote!(router)
    };
    Ok(quote! {
        ::scafra::__scafra_require_web! {
        #input

        impl #controller {
            #(#handlers)*

            #[doc(hidden)]
            pub fn __scafra_register_routes_with(
                mut router: ::scafra::web::axum::Router,
                controller: Self,
            ) -> ::scafra::web::axum::Router {
                let controller = ::std::sync::Arc::new(controller);
                #(#registrations)*
                router
            }
        }

        impl ::scafra::web::ControllerRoutes for #controller {
            fn register_routes_with(
                router: ::scafra::web::axum::Router,
                controller: Self,
            ) -> ::scafra::web::axum::Router {
                Self::__scafra_register_routes_with(router, controller)
            }

            fn route_metadata() -> &'static [::scafra::web::RouteMetadata] {
                #metadata_ident
            }
        }

        #[doc(hidden)]
        #[allow(non_upper_case_globals)]
        const #metadata_ident: &[::scafra::web::RouteMetadata] = &[
            #(#metadata),*
        ];

        #[doc(hidden)]
        #[allow(non_upper_case_globals)]
        const #authorization_metadata_ident: &[::scafra::web::RouteAuthorizationMetadata] = &[
            #(#authorization_metadata),*
        ];

        #[doc(hidden)]
        #[allow(non_snake_case)]
        fn #register_ident(router: ::scafra::web::axum::Router) -> ::scafra::web::axum::Router {
            // Graph-composed controllers are registered with their constructed
            // instances. Legacy default construction is opt-in with
            // `#[routes(default)]`.
            #default_registration
        }

        ::scafra::web::__private::inventory::submit! {
            ::scafra::web::ControllerRegistration {
                controller: stringify!(#controller),
                register: #register_ident,
                routes: #metadata_ident,
            }
        }

        ::scafra::web::__private::inventory::submit! {
            ::scafra::web::ControllerAuthorizationRegistration {
                controller: stringify!(#controller),
                routes: #authorization_metadata_ident,
            }
        }

        #(#descriptions)*
        }
    })
}

fn validate_handler_signature(method: &syn::ImplItemFn) -> Result<()> {
    if method.sig.asyncness.is_none() {
        return Err(Error::new_spanned(
            method.sig.fn_token,
            "route handlers must be async functions",
        ));
    }
    match method.sig.inputs.first() {
        Some(FnArg::Receiver(receiver))
            if receiver.reference.is_some() && receiver.mutability.is_none() => {}
        Some(argument) => {
            return Err(Error::new_spanned(
                argument,
                "route handlers must use '&self' as their first argument",
            ))
        }
        None => {
            return Err(Error::new_spanned(
                &method.sig.ident,
                "route handlers must have a '&self' receiver",
            ))
        }
    }
    Ok(())
}
