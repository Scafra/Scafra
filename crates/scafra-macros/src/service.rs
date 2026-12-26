use proc_macro::TokenStream;
use quote::quote;
use scafra_build::{ComponentOptions, ComponentScope};
use syn::{Data, DeriveInput, Error, Result};

pub(crate) fn expand_service(
    attr: TokenStream,
    item: TokenStream,
) -> Result<proc_macro2::TokenStream> {
    let options = ComponentOptions::parse(attr.into())?;
    let mut input = syn::parse::<DeriveInput>(item)?;
    let qualifiers = crate::parse::take_qualifiers(&mut input)?;
    let ident = &input.ident;
    let data = match &input.data {
        Data::Struct(data) => data,
        _ => {
            return Err(Error::new_spanned(
                &input,
                "`#[service]` belongs on a struct; write a function with `#[provides]` to provide another type",
            ))
        }
    };
    let state = data
        .fields
        .iter()
        .map(scafra_build::is_state_field)
        .collect::<Vec<_>>();
    let (parameters, construction) = crate::parse::constructor_parts(data, &state)?;
    let scope = if options.scope == ComponentScope::Request {
        crate::scope::request_scoped_struct(ident, &input.generics, data, &state)?
    } else {
        quote!()
    };
    let (implementation, types, bounds) = input.generics.split_for_impl();
    let default_impl = if matches!(data.fields, syn::Fields::Unit)
        && !crate::parse::has_default_derive(&input.attrs)
    {
        quote! {
            impl #implementation ::std::default::Default for #ident #types #bounds {
                fn default() -> Self { Self }
            }
        }
    } else {
        quote! {}
    };
    // A generic type may need bounds that only its uses know.
    let service = if input.generics.params.is_empty() {
        quote!(impl ::scafra::core::Service for #ident {})
    } else {
        quote!()
    };
    let input = crate::parse::without_state_markers(&input);
    Ok(quote! {
        #input
        #qualifiers

        #service
        #scope

        impl #implementation #ident #types #bounds {
            /// Used by the generated code, and by tests that make it by hand.
            pub fn new(#parameters) -> Self {
                #construction
            }
        }

        #default_impl

        ::scafra::core::__private::inventory::submit! {
            ::scafra::core::ComponentRegistration {
                name: stringify!(#ident),
                kind: ::scafra::core::ComponentKind::Service,
            }
        }
    })
}
