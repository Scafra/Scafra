use proc_macro::TokenStream;
use proc_macro2::Span;
use quote::quote;
use scafra_build::{ComponentOptions, ComponentScope};
use syn::{Data, DeriveInput, Error, FnArg, ItemFn, Result, ReturnType, Type};

pub(crate) fn expand_bean(
    attr: TokenStream,
    item: TokenStream,
) -> Result<proc_macro2::TokenStream> {
    let options = ComponentOptions::parse(attr.into())?;
    let mut input = syn::parse::<ItemFn>(item)?;
    let qualifiers = crate::parse::take_argument_qualifiers(&mut input.sig)?;
    if input
        .sig
        .generics
        .params
        .iter()
        .any(|parameter| !matches!(parameter, syn::GenericParam::Type(_)))
    {
        return Err(Error::new_spanned(
            &input.sig.generics,
            "a provider can only be generic over types",
        ));
    }
    for argument in &input.sig.inputs {
        if let FnArg::Receiver(receiver) = argument {
            return Err(Error::new_spanned(
                receiver,
                "bean providers cannot have a self receiver",
            ));
        }
    }
    let return_type = match &input.sig.output {
        ReturnType::Type(_, ty) => ty,
        ReturnType::Default => {
            return Err(Error::new_spanned(
                &input.sig,
                "say what the function provides, for example `-> Client`",
            ))
        }
    };
    let bean_output = bean_output_type(return_type)?;
    if matches!(bean_output, Type::Reference(_) | Type::ImplTrait(_)) {
        return Err(Error::new_spanned(
            bean_output,
            "bean providers must return an owned concrete type",
        ));
    }
    for parameter in input.sig.generics.type_params() {
        if !mentions(quote!(#bean_output), &parameter.ident) {
            return Err(Error::new_spanned(
                parameter,
                "the returned type must mention this type, otherwise the graph cannot choose it",
            ));
        }
    }
    let function = &input.sig.ident;
    let scope = if options.scope == ComponentScope::Request {
        crate::scope::request_scoped_function(&input, bean_output)?
    } else {
        quote!()
    };
    Ok(quote! {
        #input
        #qualifiers
        #scope

        ::scafra::core::__private::inventory::submit! {
            ::scafra::core::ComponentRegistration {
                name: stringify!(#function),
                kind: ::scafra::core::ComponentKind::Bean,
            }
        }
    })
}

fn bean_output_type(return_type: &Type) -> Result<&Type> {
    if let Type::Path(path) = return_type {
        if let Some(segment) = path.path.segments.last() {
            if segment.ident == "Result" {
                if let syn::PathArguments::AngleBracketed(arguments) = &segment.arguments {
                    let mut types = arguments.args.iter();
                    if let Some(syn::GenericArgument::Type(output)) = types.next() {
                        // `Result<T>` is an alias, such as `scafra::Result`.
                        if matches!(types.next(), None | Some(syn::GenericArgument::Type(_)))
                            && arguments.args.len() <= 2
                        {
                            return Ok(output);
                        }
                    }
                }
            }
        }
    }
    Ok(return_type)
}
pub(crate) fn expand_post_processor(
    attr: TokenStream,
    item: TokenStream,
) -> Result<proc_macro2::TokenStream> {
    if !attr.is_empty() {
        return Err(Error::new(
            Span::call_site(),
            "the post_processor attribute takes no arguments",
        ));
    }
    let input = syn::parse::<DeriveInput>(item)?;
    let ident = &input.ident;
    crate::parse::reject_generics(&input.generics)?;
    let data = match &input.data {
        Data::Struct(data) => data,
        _ => {
            return Err(Error::new_spanned(
                &input,
                "`#[post_processor]` belongs on a struct",
            ))
        }
    };
    let default_construction = crate::parse::default_construction(data);
    let default_impl = if crate::parse::has_default_derive(&input.attrs) {
        quote! {}
    } else {
        quote! {
            impl ::std::default::Default for #ident {
                fn default() -> Self {
                    #default_construction
                }
            }
        }
    };
    Ok(quote! {
        #input
        #default_impl

        ::scafra::core::__private::inventory::submit! {
            ::scafra::core::PostProcessorRegistration {
                name: stringify!(#ident),
                create: || Box::new(#ident::default()),
            }
        }
    })
}

fn mentions(tokens: proc_macro2::TokenStream, name: &syn::Ident) -> bool {
    tokens.into_iter().any(|token| match token {
        proc_macro2::TokenTree::Ident(ident) => ident == *name,
        proc_macro2::TokenTree::Group(group) => mentions(group.stream(), name),
        _ => false,
    })
}
