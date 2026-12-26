//! `#[derive(Problem)]` turns the variants of an error type into responses.

use proc_macro2::TokenStream;
use quote::quote;
use syn::{
    punctuated::Punctuated, Data, DeriveInput, Error, Expr, ExprLit, Fields, Lit, LitStr, Meta,
    Result, Token, Variant,
};

enum Answer {
    /// The inner error knows its own response. With `from`, `?` turns it into
    /// this variant.
    Transparent { from: bool },
    Described {
        status: u16,
        code: String,
        detail: Option<LitStr>,
    },
}

fn answer(variant: &Variant) -> Result<Answer> {
    let mut status = None;
    let mut code = None;
    let mut detail = None;
    for attribute in variant
        .attrs
        .iter()
        .filter(|attribute| attribute.path().is_ident("problem"))
    {
        for option in attribute.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)? {
            match option {
                Meta::Path(path) if path.is_ident("transparent") || path.is_ident("from") => {
                    if variant.fields.len() == 1 {
                        let from = path.is_ident("from");
                        return Ok(Answer::Transparent { from });
                    }
                    return Err(Error::new_spanned(
                        path,
                        "a transparent variant holds exactly one error",
                    ));
                }
                Meta::NameValue(value) => {
                    let Expr::Lit(ExprLit { lit, .. }) = value.value else {
                        return Err(Error::new_spanned(value.value, "expected a fixed value"));
                    };
                    match (&lit, value.path.get_ident().map(ToString::to_string).as_deref()) {
                        (Lit::Int(number), Some("status")) => {
                            let number_value = number.base10_parse::<u16>()?;
                            if !(400..600).contains(&number_value) {
                                return Err(Error::new_spanned(
                                    number,
                                    "a problem has a status from 400 to 599",
                                ));
                            }
                            status = Some(number_value);
                        }
                        (Lit::Str(text), Some("code")) => code = Some(text.value()),
                        (Lit::Str(text), Some("detail")) => detail = Some(text.clone()),
                        _ => {
                            return Err(Error::new_spanned(
                                value.path,
                                "expected `status = 404`, `code = \"...\"` or `detail = \"...\"`",
                            ))
                        }
                    }
                }
                other => {
                    return Err(Error::new_spanned(
                        other,
                        "expected `status = 404`, `code = \"...\"`, `detail = \"...\"` `transparent` or `from`",
                    ))
                }
            }
        }
    }
    let status = status.ok_or_else(|| {
        Error::new_spanned(
            variant,
            "add the response of this variant, for example `#[problem(status = 404)]`",
        )
    })?;
    Ok(Answer::Described {
        status,
        code: code.unwrap_or_else(|| snake_case(&variant.ident.to_string())),
        detail,
    })
}

fn snake_case(name: &str) -> String {
    let mut result = String::new();
    for (index, character) in name.chars().enumerate() {
        if character.is_uppercase() && index > 0 {
            result.push('_');
        }
        result.extend(character.to_lowercase());
    }
    result
}

pub(crate) fn expand_problem(input: DeriveInput) -> Result<TokenStream> {
    crate::parse::reject_generics(&input.generics)?;
    let name = &input.ident;
    let Data::Enum(data) = &input.data else {
        return Err(Error::new_spanned(
            name,
            "Problem can only be derived for an enum",
        ));
    };
    let mut arms = Vec::new();
    let mut documented = Vec::new();
    let mut conversions = Vec::new();
    for variant in &data.variants {
        let variant_name = &variant.ident;
        match answer(variant)? {
            Answer::Transparent { from } => {
                let field = variant.fields.iter().next();
                let pattern = match field.and_then(|field| field.ident.as_ref()) {
                    Some(field) => quote!({ #field: inner }),
                    None => quote!((inner)),
                };
                if let Some(inner) = field.map(|field| &field.ty).filter(|_| from) {
                    conversions.push(quote! {
                        impl ::core::convert::From<#inner> for #name {
                            fn from(inner: #inner) -> Self {
                                Self::#variant_name #pattern
                            }
                        }
                    });
                }
                arms.push(
                    quote!(#name::#variant_name #pattern => ::scafra::web::AppError::from(inner)),
                );
            }
            Answer::Described {
                status,
                code,
                detail,
            } => {
                let pattern = match &variant.fields {
                    Fields::Named(_) => quote!({ .. }),
                    Fields::Unnamed(_) => quote!((..)),
                    Fields::Unit => quote!(),
                };
                let set_detail = detail.as_ref().map(|detail| quote!(.detail(#detail)));
                // The cause stays on the server.
                let log = (status >= 500).then(|| {
                    quote! {
                        ::scafra::__private::tracing::error!(
                            error_kind = concat!(module_path!(), "::", stringify!(#name), "::", stringify!(#variant_name)),
                            "request failed"
                        );
                    }
                });
                arms.push(quote! {
                    #name::#variant_name #pattern => {
                        #log
                        ::scafra::web::Problem::new(#status, #code) #set_detail .into()
                    }
                });
                let text = detail.map(|detail| detail.value()).unwrap_or_default();
                documented.push(quote!((#status, #code, #text)));
            }
        }
    }
    Ok(quote! {
        #(#conversions)*

        impl ::core::convert::From<#name> for ::scafra::web::AppError {
            fn from(error: #name) -> Self {
                match error {
                    #(#arms),*
                }
            }
        }

        impl ::scafra::web::axum::response::IntoResponse for #name {
            fn into_response(self) -> ::scafra::web::axum::response::Response {
                ::scafra::web::axum::response::IntoResponse::into_response(
                    ::scafra::web::AppError::from(self),
                )
            }
        }

        ::scafra::__scafra_if_openapi! {
            impl ::scafra::web::openapi::ApiProblem for #name {
                const PROBLEMS: &'static [(u16, &'static str, &'static str)] = &[#(#documented),*];
            }
        }
    })
}
