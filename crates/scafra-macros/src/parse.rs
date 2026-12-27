use quote::{format_ident, quote};
use syn::{Attribute, Data, DataStruct, DeriveInput, Error, FnArg, Path, Result, Signature};

/// Removes `#[qualifier(Marker)]` from fields. The returned code uses each
/// marker, so a misspelled name is an error at the place it is written.
pub(crate) fn take_qualifiers(input: &mut DeriveInput) -> Result<proc_macro2::TokenStream> {
    let mut markers = Vec::new();
    if let Data::Struct(data) = &mut input.data {
        for field in &mut data.fields {
            take_marker(&mut field.attrs, &mut markers)?;
        }
    }
    Ok(use_markers(&markers))
}

pub(crate) fn take_argument_qualifiers(
    signature: &mut Signature,
) -> Result<proc_macro2::TokenStream> {
    let mut markers = Vec::new();
    for argument in &mut signature.inputs {
        if let FnArg::Typed(argument) = argument {
            take_marker(&mut argument.attrs, &mut markers)?;
        }
    }
    Ok(use_markers(&markers))
}

fn take_marker(attributes: &mut Vec<Attribute>, markers: &mut Vec<Path>) -> Result<()> {
    for attribute in attributes
        .iter()
        .filter(|attribute| attribute.path().is_ident("qualifier"))
    {
        markers.push(attribute.parse_args()?);
    }
    attributes.retain(|attribute| {
        !attribute.path().is_ident("qualifier") && !attribute.path().is_ident("inject")
    });
    Ok(())
}

pub(crate) fn use_markers(markers: &[Path]) -> proc_macro2::TokenStream {
    quote!(#(const _: ::core::marker::PhantomData<#markers> = ::core::marker::PhantomData;)*)
}

/// The declaration without `#[state]` on its fields.
pub(crate) fn without_state_markers(input: &DeriveInput) -> DeriveInput {
    let mut input = input.clone();
    if let Data::Struct(data) = &mut input.data {
        for field in &mut data.fields {
            field
                .attrs
                .retain(|attribute| !attribute.path().is_ident("state"));
        }
    }
    input
}

/// The arguments and the body of `new`. A field with `state` starts as its
/// `Default`.
pub(crate) fn constructor_parts(
    data: &DataStruct,
    state: &[bool],
) -> Result<(proc_macro2::TokenStream, proc_macro2::TokenStream)> {
    match &data.fields {
        syn::Fields::Named(fields) => {
            let fields = fields.named.iter().zip(state).map(|(field, state)| {
                let ident = field.ident.as_ref().expect("named field has an identifier");
                let ty = &field.ty;
                (ident, format_ident!("__scafra_field_{ident}"), ty, *state)
            });
            let parameters = fields
                .clone()
                .filter(|(_, _, _, state)| !state)
                .map(|(_, parameter, ty, _)| quote!(#parameter: #ty));
            let construction = fields
                .map(|(ident, parameter, _, state)| {
                    if state {
                        quote!(#ident: ::core::default::Default::default())
                    } else {
                        quote!(#ident: #parameter)
                    }
                })
                .collect::<Vec<_>>();
            Ok((
                quote!(#(#parameters),*),
                quote!(Self { #(#construction),* }),
            ))
        }
        syn::Fields::Unnamed(fields) => {
            let fields = fields
                .unnamed
                .iter()
                .zip(state)
                .enumerate()
                .map(|(index, (field, state))| (format_ident!("field_{index}"), &field.ty, *state));
            let parameters = fields
                .clone()
                .filter(|(_, _, state)| !state)
                .map(|(ident, ty, _)| quote!(#ident: #ty));
            let construction = fields
                .map(|(ident, _, state)| {
                    if state {
                        quote!(::core::default::Default::default())
                    } else {
                        quote!(#ident)
                    }
                })
                .collect::<Vec<_>>();
            Ok((quote!(#(#parameters),*), quote!(Self(#(#construction),*))))
        }
        syn::Fields::Unit => Ok((quote!(), quote!(Self))),
    }
}

pub(crate) fn default_construction(data: &DataStruct) -> proc_macro2::TokenStream {
    match &data.fields {
        syn::Fields::Named(fields) => {
            let fields = fields.named.iter().map(|field| {
                let ident = field.ident.as_ref().expect("named field has an identifier");
                quote!(#ident: ::std::default::Default::default())
            });
            quote!(Self { #(#fields),* })
        }
        syn::Fields::Unnamed(fields) => {
            let fields = fields
                .unnamed
                .iter()
                .map(|_| quote!(::std::default::Default::default()));
            quote!(Self(#(#fields),*))
        }
        syn::Fields::Unit => quote!(Self),
    }
}

pub(crate) fn reject_generics(generics: &syn::Generics) -> Result<()> {
    if generics.params.is_empty() {
        Ok(())
    } else {
        Err(Error::new_spanned(
            generics,
            "Scafra component macros currently require non-generic structs",
        ))
    }
}

pub(crate) fn has_default_derive(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|attribute| {
        if !attribute.path().is_ident("derive") {
            return false;
        }
        let Ok(paths) = attribute
            .parse_args_with(syn::punctuated::Punctuated::<Path, syn::Token![,]>::parse_terminated)
        else {
            return false;
        };
        paths.iter().any(|path| path.is_ident("Default"))
    })
}

/// Reads `"500ms"`, `"2s"`, `"5m"` or `"1h"`.
pub(crate) fn milliseconds(value: &syn::Expr) -> Result<u64> {
    match written_milliseconds(value)? {
        0 => Err(Error::new_spanned(value, "the time must be more than zero")),
        time => Ok(time),
    }
}

fn written_milliseconds(value: &syn::Expr) -> Result<u64> {
    let syn::Expr::Lit(syn::ExprLit {
        lit: syn::Lit::Str(text),
        ..
    }) = value
    else {
        return Err(Error::new_spanned(value, "write a time as `\"2s\"`"));
    };
    let written = text.value();
    let split = written
        .find(|character: char| !character.is_ascii_digit())
        .unwrap_or(written.len());
    let (number, unit) = written.split_at(split);
    let factor = match unit {
        "ms" => 1,
        "s" => 1_000,
        "m" => 60_000,
        "h" => 3_600_000,
        _ => 0,
    };
    number
        .parse::<u64>()
        .ok()
        .and_then(|number| number.checked_mul(factor))
        .filter(|_| factor > 0)
        .ok_or_else(|| {
            Error::new_spanned(
                text,
                "write a time as `\"500ms\"`, `\"2s\"`, `\"5m\"` or `\"1h\"`",
            )
        })
}
