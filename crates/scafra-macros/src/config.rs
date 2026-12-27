use crate::validate::{documentation, public_name, serde_flag, serde_option};
use proc_macro::TokenStream;
use proc_macro2::Span;
use quote::quote;
use syn::{
    Attribute, Data, DataStruct, DeriveInput, Error, Fields, GenericArgument, LitStr, Path,
    PathArguments, Result, Type,
};

pub(crate) fn expand_config(input: TokenStream) -> Result<proc_macro2::TokenStream> {
    let input = syn::parse::<DeriveInput>(input)?;
    let ident = &input.ident;
    reject_config_generics(&input.generics)?;
    let data = match &input.data {
        Data::Struct(data) => data,
        _ => {
            return Err(Error::new_spanned(
                &input,
                "Config can only be derived for a struct",
            ))
        }
    };
    let prefix =
        parse_config_prefix(&input.attrs)?.unwrap_or_else(|| LitStr::new("", Span::call_site()));
    let mut validations = config_validations(data, &prefix.value())?;
    validations.extend(rules(&input.attrs, data, &prefix.value())?);

    let (fields, open) = config_fields(&input.attrs, data)?;

    Ok(quote! {
        impl ::scafra::config::Config for #ident {
            type Error = ::scafra::config::ValidationError;

            fn validate(&self) -> ::std::result::Result<(), Self::Error> {
                self.validation_problems()
                    .into_iter()
                    .next()
                    .map_or(::std::result::Result::Ok(()), ::std::result::Result::Err)
            }

            fn validation_problems(&self) -> ::std::vec::Vec<::scafra::config::ValidationError> {
                #[allow(unused_mut)]
                let mut problems = ::std::vec::Vec::new();
                #(#validations)*
                problems
            }

            fn validation_details(
                error: &Self::Error,
            ) -> ::std::option::Option<::scafra::config::ValidationError> {
                ::std::option::Option::Some(error.clone())
            }
        }

        impl #ident {
            /// The section of the configuration that this is read from.
            pub const CONFIG_PREFIX: &'static str = #prefix;
        }

        impl ::scafra::config::ConfigProperties for #ident {
            const CONFIG_PREFIX: &'static str = #prefix;
        }

        ::scafra::core::__private::inventory::submit! {
            ::scafra::config::ConfigNamespace {
                prefix: #prefix,
                fields: &[#(#fields),*],
                open: #open,
                defaults: || {
                    #[allow(unused_imports)]
                    use ::scafra::config::NoDefaults as _;
                    ::scafra::config::DefaultsOf::<#ident>::new().defaults()
                },
            }
        }
    })
}

/// The rules of `#[validate]`, which are the same as for a request.
fn rules(
    attrs: &[Attribute],
    data: &DataStruct,
    prefix: &str,
) -> Result<Vec<proc_macro2::TokenStream>> {
    let rules = crate::validate::checks(attrs, &data.fields)?;
    Ok(rules
        .into_iter()
        .map(|(name, check)| {
            let key = match prefix {
                "" => name,
                prefix => format!("{prefix}.{name}"),
            };
            quote! {{
                #[allow(
                    unused_variables,
                    clippy::manual_range_contains,
                    clippy::nonminimal_bool,
                    clippy::unnecessary_map_or
                )]
                {
                    let path = #prefix;
                    let mut found = ::scafra::foundation::FieldErrors::new();
                    let errors = &mut found;
                    #check
                    for error in found.0 {
                        let below = error.field.strip_prefix(#key).unwrap_or_default();
                        let below = below.trim_start_matches('.');
                        problems.push(::scafra::config::ValidationError {
                            field: #key,
                            message: if below.is_empty() {
                                error.message
                            } else {
                                ::std::format!("`{below}` {}", error.message)
                            },
                        });
                    }
                }
            }}
        })
        .collect())
}

/// Name, comment and type of each field, and whether other keys can occur.
fn config_fields(
    attrs: &[Attribute],
    data: &DataStruct,
) -> Result<(Vec<proc_macro2::TokenStream>, bool)> {
    let Fields::Named(named) = &data.fields else {
        return Ok((Vec::new(), true));
    };
    let rename_all = serde_option(attrs, "rename_all", "deserialize")?;
    let mut fields = Vec::new();
    // The only field of such a struct has no name of its own.
    let mut open = serde_flag(attrs, "transparent")?;
    for field in &named.named {
        open |= serde_flag(&field.attrs, "flatten")?;
        let name = public_name(field, rename_all.as_deref())?;
        let documentation = documentation(&field.attrs);
        let ty = &field.ty;
        let kind = quote!(#ty).to_string();
        let required = parse_required_field_option(&field.attrs)?.is_some();
        let names = serde_option(&field.attrs, "alias", "deserialize")?;
        for name in std::iter::once(name).chain(names) {
            fields.push(quote!(::scafra::config::ConfigField {
                name: #name,
                documentation: #documentation,
                kind: #kind,
                required: #required,
            }));
        }
    }
    Ok((fields, open))
}

fn reject_config_generics(generics: &syn::Generics) -> Result<()> {
    if generics.params.is_empty() {
        Ok(())
    } else {
        Err(Error::new_spanned(
            generics,
            "Config derive currently requires a non-generic struct",
        ))
    }
}

fn parse_config_prefix(attrs: &[Attribute]) -> Result<Option<LitStr>> {
    let mut prefix = None;

    for attribute in attrs
        .iter()
        .filter(|attribute| attribute.path().is_ident("config"))
    {
        let options = attribute.parse_args_with(
            syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated,
        )?;
        if options.is_empty() {
            return Err(Error::new_spanned(
                attribute,
                "the config attribute must specify `prefix = \"...\"`",
            ));
        }

        for option in options {
            let syn::Meta::NameValue(value) = option else {
                return Err(Error::new_spanned(
                    option,
                    "unknown config option; expected `prefix = \"...\"`",
                ));
            };
            if !value.path.is_ident("prefix") {
                return Err(Error::new_spanned(
                    value.path,
                    "unknown config option; expected `prefix = \"...\"`",
                ));
            }
            if prefix.is_some() {
                return Err(Error::new_spanned(
                    value.path,
                    "duplicate config option `prefix`",
                ));
            }
            let syn::Expr::Lit(expression) = value.value else {
                return Err(Error::new_spanned(
                    value.value,
                    "config prefix must be a string literal",
                ));
            };
            let syn::Lit::Str(literal) = expression.lit else {
                return Err(Error::new_spanned(
                    expression.lit,
                    "config prefix must be a string literal",
                ));
            };
            prefix = Some(literal);
        }
    }

    Ok(prefix)
}

#[derive(Clone, Copy)]
enum RequiredFieldKind {
    String,
    Option,
}

fn config_validations(data: &DataStruct, prefix: &str) -> Result<Vec<proc_macro2::TokenStream>> {
    match &data.fields {
        Fields::Named(fields) => fields
            .named
            .iter()
            .map(|field| {
                let Some(()) = parse_required_field_option(&field.attrs)? else {
                    return Ok(None);
                };
                let field_name = field
                    .ident
                    .as_ref()
                    .expect("named config field has an identifier");
                let key = if prefix.is_empty() {
                    field_name.to_string()
                } else {
                    format!("{prefix}.{field_name}")
                };
                let validation = match required_field_kind(&field.ty) {
                    Some(RequiredFieldKind::String) => quote! {
                        if self.#field_name.trim().is_empty() {
                            problems.push(::scafra::config::ValidationError {
                                field: #key,
                                message: "must not be blank".to_owned(),
                            });
                        }
                    },
                    Some(RequiredFieldKind::Option) => quote! {
                        if self.#field_name.is_none() {
                            problems.push(::scafra::config::ValidationError {
                                field: #key,
                                message: "must be present".to_owned(),
                            });
                        }
                    },
                    None => {
                        return Err(Error::new_spanned(
                            &field.ty,
                            "config(required) supports only String, std::string::String, Option<T>, or std::option::Option<T>",
                        ))
                    }
                };
                Ok(Some(validation))
            })
            .collect::<Result<Vec<_>>>()
            .map(|validations| validations.into_iter().flatten().collect()),
        Fields::Unnamed(fields) => {
            for field in &fields.unnamed {
                if parse_required_field_option(&field.attrs)?.is_some() {
                    return Err(Error::new_spanned(
                        field,
                        "config(required) requires a named field",
                    ));
                }
            }
            Ok(Vec::new())
        }
        Fields::Unit => Ok(Vec::new()),
    }
}

fn parse_required_field_option(attrs: &[Attribute]) -> Result<Option<()>> {
    let mut required = false;

    for attribute in attrs
        .iter()
        .filter(|attribute| attribute.path().is_ident("config"))
    {
        let options = attribute.parse_args_with(
            syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated,
        )?;
        if options.is_empty() {
            return Err(Error::new_spanned(
                attribute,
                "the field config attribute must specify `required`",
            ));
        }

        for option in options {
            match option {
                syn::Meta::Path(path) if path.is_ident("required") => {
                    if required {
                        return Err(Error::new_spanned(
                            path,
                            "duplicate field config option `required`",
                        ));
                    }
                    required = true;
                }
                syn::Meta::NameValue(value) if value.path.is_ident("required") => {
                    return Err(Error::new_spanned(
                        value,
                        "config(required) does not take a value; use `#[config(required)]`",
                    ));
                }
                other => {
                    return Err(Error::new_spanned(
                        other,
                        "unknown field config option; expected `required`",
                    ));
                }
            }
        }
    }

    Ok(required.then_some(()))
}

fn required_field_kind(ty: &Type) -> Option<RequiredFieldKind> {
    let Type::Path(type_path) = ty else {
        return None;
    };
    if type_path.qself.is_some() {
        return None;
    }

    if path_has_segments(&type_path.path, &["String"])
        || path_has_segments(&type_path.path, &["std", "string", "String"])
    {
        return Some(RequiredFieldKind::String);
    }

    let segments = type_path.path.segments.iter().collect::<Vec<_>>();
    let is_option_path = path_has_names(&type_path.path, &["Option"])
        || path_has_names(&type_path.path, &["std", "option", "Option"]);
    if !is_option_path {
        return None;
    }
    let option = segments.last()?;
    let PathArguments::AngleBracketed(arguments) = &option.arguments else {
        return None;
    };
    (arguments.args.len() == 1 && matches!(arguments.args.first(), Some(GenericArgument::Type(_))))
        .then_some(RequiredFieldKind::Option)
}

fn path_has_segments(path: &Path, expected: &[&str]) -> bool {
    path.segments.len() == expected.len()
        && path
            .segments
            .iter()
            .zip(expected)
            .all(|(segment, expected)| segment.ident == *expected && segment.arguments.is_empty())
}

fn path_has_names(path: &Path, expected: &[&str]) -> bool {
    path.segments.len() == expected.len()
        && path
            .segments
            .iter()
            .zip(expected)
            .enumerate()
            .all(|(index, (segment, expected))| {
                segment.ident == *expected
                    && (index + 1 == path.segments.len() || segment.arguments.is_empty())
            })
}
