//! Components with `scope = request`. As in a route, `Arc<...>` comes from the
//! graph and everything else is read from the request.

use proc_macro2::{Ident, TokenStream};
use quote::{format_ident, quote};
use scafra_build::is_injected_argument;
use syn::{DataStruct, Error, FnArg, Generics, ItemFn, Result, Type};

pub(crate) fn request_scoped_struct(
    ident: &Ident,
    generics: &Generics,
    data: &DataStruct,
    state: &[bool],
) -> Result<TokenStream> {
    if !generics.params.is_empty() {
        return Err(Error::new_spanned(
            generics,
            "a component with `scope = request` cannot be generic",
        ));
    }
    let types = data
        .fields
        .iter()
        .zip(state)
        .filter(|(_, state)| !**state)
        .map(|(field, _)| field.ty.clone())
        .collect::<Vec<_>>();
    let factory = factory(
        &types,
        &quote!(#ident),
        |names| quote!(::core::result::Result::<_, ::core::convert::Infallible>::Ok(#ident::new(#(#names),*))),
    );
    Ok(quote! {
        ::scafra::__scafra_require_web! {
        impl ::scafra::web::RequestScoped for #ident {}

        impl #ident {
            #[doc(hidden)]
            #[allow(private_interfaces)]
            pub(crate) fn __scafra_scope #factory
        }
        }
    })
}

pub(crate) fn request_scoped_function(input: &ItemFn, output: &Type) -> Result<TokenStream> {
    let types = input
        .sig
        .inputs
        .iter()
        .filter_map(|argument| match argument {
            FnArg::Typed(argument) => Some((*argument.ty).clone()),
            FnArg::Receiver(_) => None,
        })
        .collect::<Vec<_>>();
    let name = &input.sig.ident;
    let companion = format_ident!("__scafra_scope_{name}");
    let awaited = input.sig.asyncness.map(|_| quote!(.await));
    let fallible = matches!(&input.sig.output, syn::ReturnType::Type(_, ty) if **ty != *output);
    let factory = factory(&types, &quote!(#output), |names| {
        let call = quote!(#name(#(#names),*) #awaited);
        if fallible {
            call
        } else {
            quote!(::core::result::Result::<_, ::core::convert::Infallible>::Ok(#call))
        }
    });
    Ok(quote! {
        ::scafra::__scafra_require_web! {
        impl ::scafra::web::RequestScoped for #output {}

        #[doc(hidden)]
        #[allow(private_interfaces, non_snake_case)]
        pub(crate) fn #companion #factory
        }
    })
}

/// The arguments, return type and body of a function that takes the values
/// from the graph and returns the factory.
fn factory(
    types: &[Type],
    output: &TokenStream,
    construct: impl FnOnce(&[Ident]) -> TokenStream,
) -> TokenStream {
    let names = (0..types.len())
        .map(|index| format_ident!("argument_{index}"))
        .collect::<Vec<_>>();
    let (injected, extracted): (Vec<_>, Vec<_>) = names
        .iter()
        .zip(types)
        .partition(|(_, ty)| is_injected_argument(ty));
    let (injected, injected_types): (Vec<_>, Vec<_>) = injected.into_iter().unzip();
    let (extracted, extracted_types): (Vec<_>, Vec<_>) = extracted.into_iter().unzip();
    let construct = construct(&names);
    quote! {
        ((#(#injected,)*): (#(#injected_types,)*)) -> ::scafra::web::ScopeFactory<#output> {
            ::scafra::web::scope_factory(move |parts| {
                #(let #injected = ::core::clone::Clone::clone(&#injected);)*
                ::std::boxed::Box::pin(async move {
                    #(
                        let #extracted = <#extracted_types as ::scafra::web::axum::extract::FromRequestParts<()>>::from_request_parts(parts, &())
                            .await
                            .map_err(::scafra::web::axum::response::IntoResponse::into_response)?;
                    )*
                    let _ = &parts;
                    let result = #construct;
                    result.map_err(::scafra::web::axum::response::IntoResponse::into_response)
                })
            })
        }
    }
}
