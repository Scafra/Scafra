//! `#[derive(Validate)]` and `#[derive(Schema)]`. Both read the same rules, so
//! the API description always shows what the server checks.

use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::{
    parse::{Parse, ParseStream},
    punctuated::Punctuated,
    Attribute, Data, DeriveInput, Error, Expr, Fields, LitStr, Meta, Path, Result, Token,
};

enum Rule {
    Length(Option<Expr>, Option<Expr>),
    Range(Option<Expr>, Option<Expr>),
    Email,
    Pattern(LitStr),
    Required,
    Nested,
    Custom(Path),
}

struct Limits(Option<Expr>, Option<Expr>);

impl Parse for Limits {
    fn parse(input: ParseStream<'_>) -> Result<Self> {
        let mut limits = Self(None, None);
        for option in Punctuated::<syn::MetaNameValue, Token![,]>::parse_terminated(input)? {
            if option.path.is_ident("min") {
                limits.0 = Some(option.value);
            } else if option.path.is_ident("max") {
                limits.1 = Some(option.value);
            } else {
                return Err(Error::new_spanned(option.path, "expected `min` or `max`"));
            }
        }
        if limits.0.is_none() && limits.1.is_none() {
            return Err(input.error("write `min = ...`, `max = ...` or both"));
        }
        if let (Some(least), Some(most)) = (&limits.0, &limits.1) {
            if number(least)
                .zip(number(most))
                .is_some_and(|(least, most)| least > most)
            {
                return Err(Error::new_spanned(
                    least,
                    "`min` is more than `max`, so no value is valid",
                ));
            }
        }
        Ok(limits)
    }
}

/// The value of a number that is written as one, and not as a constant.
fn number(value: &Expr) -> Option<f64> {
    match value {
        Expr::Lit(value) => match &value.lit {
            syn::Lit::Int(value) => value.base10_parse().ok(),
            syn::Lit::Float(value) => value.base10_parse().ok(),
            _ => None,
        },
        Expr::Unary(value) if matches!(value.op, syn::UnOp::Neg(_)) => {
            number(&value.expr).map(|number| -number)
        }
        _ => None,
    }
}

fn rules(attributes: &[Attribute]) -> Result<Vec<Rule>> {
    let mut rules = Vec::new();
    for attribute in attributes
        .iter()
        .filter(|attribute| attribute.path().is_ident("validate"))
    {
        for option in attribute.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)? {
            let name = option
                .path()
                .get_ident()
                .map(ToString::to_string)
                .unwrap_or_default();
            rules.push(match (name.as_str(), &option) {
                ("length", Meta::List(list)) => {
                    let limits = list.parse_args::<Limits>()?;
                    Rule::Length(limits.0, limits.1)
                }
                ("range", Meta::List(list)) => {
                    let limits = list.parse_args::<Limits>()?;
                    Rule::Range(limits.0, limits.1)
                }
                ("email", Meta::Path(_)) => Rule::Email,
                ("required", Meta::Path(_)) => Rule::Required,
                ("nested", Meta::Path(_)) => Rule::Nested,
                ("pattern", Meta::NameValue(value)) => {
                    let Expr::Lit(syn::ExprLit {
                        lit: syn::Lit::Str(pattern),
                        ..
                    }) = &value.value
                    else {
                        return Err(Error::new_spanned(&value.value, "expected text in quotes"));
                    };
                    regex_syntax::parse(&pattern.value()).map_err(|error| {
                        Error::new_spanned(pattern, format!("invalid pattern: {error}"))
                    })?;
                    Rule::Pattern(pattern.clone())
                }
                ("custom", Meta::NameValue(value)) => match &value.value {
                    Expr::Path(path) => Rule::Custom(path.path.clone()),
                    other => {
                        return Err(Error::new_spanned(
                            other,
                            "expected the name of a function, for example `custom = not_reserved`",
                        ))
                    }
                },
                _ => {
                    return Err(Error::new_spanned(
                        option,
                        "unknown rule; expected `length(min = 1, max = 100)`, `range(min = 1)`, `email`, `pattern = \"...\"`, `required`, `nested` or `custom = function`",
                    ))
                }
            });
        }
    }
    Ok(rules)
}

pub(crate) fn expand_validate(input: DeriveInput) -> Result<TokenStream> {
    let name = &input.ident;
    let Data::Struct(data) = &input.data else {
        return Err(Error::new_spanned(
            name,
            "Validate can only be derived for a struct",
        ));
    };
    let checks = checks(&input.attrs, &data.fields)?
        .into_iter()
        .map(|(_, check)| check);
    let (implementation, types, conditions) = input.generics.split_for_impl();
    Ok(quote! {
        impl #implementation ::scafra::foundation::Validate for #name #types #conditions {
            #[allow(
                unused_variables,
                clippy::manual_range_contains,
                clippy::nonminimal_bool,
                clippy::unnecessary_map_or
            )]
            fn validate_into(
                &self,
                path: &str,
                errors: &mut ::scafra::foundation::FieldErrors,
            ) {
                #(#checks)*
            }
        }
    })
}

/// The name of each field that has rules, and what checks one of them. It
/// expects `self`, `path` and `errors`.
pub(crate) fn checks(
    attributes: &[Attribute],
    fields: &Fields,
) -> Result<Vec<(String, TokenStream)>> {
    let rename_all = serde_option(attributes, "rename_all", "deserialize")?;
    let support = quote!(::scafra::foundation::rules);
    let mut checks = Vec::new();
    for (index, field) in fields.iter().enumerate() {
        let member = match &field.ident {
            Some(name) => syn::Member::Named(name.clone()),
            None => syn::Member::Unnamed(index.into()),
        };
        // The name the client knows.
        let public = match &field.ident {
            Some(_) => public_name(field, rename_all.as_deref())?,
            None => index.to_string(),
        };
        let value = quote!(self.#member);
        for rule in rules(&field.attrs)? {
            let add = |code: &str, message: TokenStream| quote!(errors.add(#support::join(path, #public), #code, #message););
            let add_limits =
                |code: &str, message: TokenStream, minimum: &Option<_>, maximum: &Option<_>| {
                    let limit = |name: &str, value: &Option<_>| {
                        value.as_ref().map(
                            |value| quote!((#name, ::std::string::ToString::to_string(&#value)),),
                        )
                    };
                    let (minimum, maximum) = (limit("min", minimum), limit("max", maximum));
                    quote!(errors.add_with_limits(
                    #support::join(path, #public), #code, #message, ::std::vec![#minimum #maximum],
                );)
                };
            let check = match rule {
                Rule::Length(minimum, maximum) => {
                    let low = minimum.as_ref().map(|limit| quote!(|| length < #limit));
                    let high = maximum.as_ref().map(|limit| quote!(|| length > #limit));
                    let error = {
                        let (least, most) =
                            (optional(minimum.as_ref()), optional(maximum.as_ref()));
                        let message = quote!(#support::length_message(#least, #most));
                        add_limits("length", message, &minimum, &maximum)
                    };
                    quote! {
                        if #support::Length::length(&#value).is_some_and(|length: usize| false #low #high) {
                            #error
                        }
                    }
                }
                Rule::Range(minimum, maximum) => {
                    let low = minimum
                        .as_ref()
                        .map(|limit| quote!(|| #support::Bounded::below(&#value, &#limit)));
                    let high = maximum
                        .as_ref()
                        .map(|limit| quote!(|| #support::Bounded::above(&#value, &#limit)));
                    let message = match (&minimum, &maximum) {
                        (Some(minimum), Some(maximum)) => {
                            quote!(format!("must be between {} and {}", #minimum, #maximum))
                        }
                        (Some(minimum), None) => quote!(format!("must be {} or more", #minimum)),
                        (_, maximum) => quote!(format!("must be {} or less", #maximum)),
                    };
                    let error = add_limits("range", message, &minimum, &maximum);
                    quote!(if false #low #high { #error })
                }
                Rule::Email => {
                    let error = add("email", quote!("must be an email address"));
                    quote! {
                        if #support::Text::text(&#value).is_some_and(|text| !#support::is_email(text)) {
                            #error
                        }
                    }
                }
                Rule::Pattern(pattern) => {
                    let error = add("pattern", quote!("has an invalid format"));
                    quote! {{
                        static PATTERN: ::std::sync::LazyLock<
                            ::core::option::Option<::scafra::__private::regex::Regex>,
                        > = ::std::sync::LazyLock::new(|| {
                            ::scafra::__private::regex::Regex::new(#pattern).ok()
                        });
                        // The macro has compiled the pattern once. If it cannot
                        // be compiled here, no value is accepted.
                        if #support::Text::text(&#value).is_some_and(|text| {
                            !PATTERN.as_ref().is_some_and(|pattern| pattern.is_match(text))
                        }) {
                            #error
                        }
                    }}
                }
                Rule::Required => {
                    let error = add("required", quote!("is required"));
                    quote!(if #value.is_none() { #error })
                }
                Rule::Nested => quote! {
                    ::scafra::foundation::Validate::validate_into(
                        &#value,
                        &#support::join(path, #public),
                        errors,
                    );
                },
                Rule::Custom(function) => {
                    let error = add("custom", quote!(message.to_string()));
                    quote! {
                        if let ::core::result::Result::Err(message) = #function(&#value) {
                            #error
                        }
                    }
                }
            };
            checks.push((public.clone(), check));
        }
    }
    Ok(checks)
}

fn optional(value: Option<&Expr>) -> TokenStream {
    match value {
        Some(value) => quote!(::core::option::Option::Some(#value)),
        None => quote!(::core::option::Option::None),
    }
}

/// The name of a field in JSON and YAML.
pub(crate) fn public_name(field: &syn::Field, rename_all: Option<&str>) -> Result<String> {
    if let Some(name) = serde_option(&field.attrs, "rename", "deserialize")? {
        return Ok(name);
    }
    let name = field
        .ident
        .as_ref()
        .map(ToString::to_string)
        .unwrap_or_default();
    let name = name.trim_start_matches("r#");
    Ok(rename_all.map_or_else(|| name.to_owned(), |rule| rename(name, rule)))
}

/// Whether `#[serde(flag)]` is present.
pub(crate) fn serde_flag(attributes: &[Attribute], flag: &str) -> Result<bool> {
    for attribute in attributes
        .iter()
        .filter(|attribute| attribute.path().is_ident("serde"))
    {
        let options = attribute.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)?;
        if options
            .iter()
            .any(|meta| matches!(meta, Meta::Path(path) if path.is_ident(flag)))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The comment above an item, without the space after `///`.
pub(crate) fn documentation(attributes: &[Attribute]) -> String {
    attributes
        .iter()
        .filter_map(|attribute| match &attribute.meta {
            Meta::NameValue(meta) if meta.path.is_ident("doc") => match &meta.value {
                Expr::Lit(syn::ExprLit {
                    lit: syn::Lit::Str(text),
                    ..
                }) => Some(text.value().trim().to_owned()),
                _ => None,
            },
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Reads `#[serde(rename = "x")]` and `#[serde(rename(deserialize = "x"))]`.
pub(crate) fn serde_option(
    attributes: &[Attribute],
    option: &str,
    direction: &str,
) -> Result<Option<String>> {
    let mut result = None;
    for attribute in attributes
        .iter()
        .filter(|attribute| attribute.path().is_ident("serde"))
    {
        for meta in attribute.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)? {
            let candidates = match meta {
                Meta::NameValue(value) if value.path.is_ident(option) => vec![value],
                Meta::List(list) if list.path.is_ident(option) => list
                    .parse_args_with(Punctuated::<syn::MetaNameValue, Token![,]>::parse_terminated)?
                    .into_iter()
                    .filter(|value| value.path.is_ident(direction))
                    .collect(),
                _ => continue,
            };
            for value in candidates {
                if let Expr::Lit(syn::ExprLit {
                    lit: syn::Lit::Str(text),
                    ..
                }) = value.value
                {
                    result = Some(text.value());
                }
            }
        }
    }
    Ok(result)
}

/// The same conversions as Serde.
fn rename(name: &str, rule: &str) -> String {
    let pascal = || {
        name.split('_')
            .map(|word| {
                let mut characters = word.chars();
                characters.next().map_or_else(String::new, |first| {
                    first.to_ascii_uppercase().to_string() + characters.as_str()
                })
            })
            .collect::<String>()
    };
    match rule {
        "UPPERCASE" | "SCREAMING_SNAKE_CASE" => name.to_ascii_uppercase(),
        "PascalCase" => pascal(),
        "camelCase" => {
            let name = pascal();
            let mut characters = name.chars();
            characters.next().map_or_else(String::new, |first| {
                first.to_ascii_lowercase().to_string() + characters.as_str()
            })
        }
        "kebab-case" => name.replace('_', "-"),
        "SCREAMING-KEBAB-CASE" => name.to_ascii_uppercase().replace('_', "-"),
        _ => name.to_owned(),
    }
}

/// A copy of the type is described with Schemars. The application then needs
/// one derive and no extra dependency.
pub(crate) fn expand_schema(mut input: DeriveInput) -> Result<TokenStream> {
    crate::parse::reject_generics(&input.generics)?;
    let name = input.ident.clone();
    let title = name.to_string();
    input.ident = format_ident!("__ScafraSchemaOf{name}");
    let copy = input.ident.clone();
    input.vis = syn::Visibility::Inherited;
    input.attrs.retain(is_description);
    let has_name = input
        .attrs
        .iter()
        .any(|attribute| attribute.path().is_ident("schemars"));
    match &mut input.data {
        Data::Struct(data) => describe_fields(&mut data.fields)?,
        Data::Enum(data) => {
            for variant in &mut data.variants {
                variant.attrs.retain(is_description);
                variant.discriminant = None;
                describe_fields(&mut variant.fields)?;
            }
        }
        Data::Union(_) => {
            return Err(Error::new_spanned(
                &name,
                "Schema cannot be derived for a union",
            ))
        }
    }
    let rename = (!has_name).then(|| quote!(#[schemars(rename = #title)]));
    Ok(quote! {
        ::scafra::__scafra_if_openapi! {
            const _: () = {
                #[derive(::scafra::web::openapi::schemars::JsonSchema)]
                #[schemars(crate = "::scafra::web::openapi::schemars")]
                #rename
                #[allow(dead_code, non_camel_case_types)]
                #input

                impl ::scafra::web::openapi::schemars::JsonSchema for #name {
                    fn schema_name() -> ::std::borrow::Cow<'static, str> {
                        <#copy as ::scafra::web::openapi::schemars::JsonSchema>::schema_name()
                    }
                    fn schema_id() -> ::std::borrow::Cow<'static, str> {
                        concat!(module_path!(), "::", #title).into()
                    }
                    fn json_schema(
                        generator: &mut ::scafra::web::openapi::schemars::SchemaGenerator,
                    ) -> ::scafra::web::openapi::schemars::Schema {
                        <#copy as ::scafra::web::openapi::schemars::JsonSchema>::json_schema(generator)
                    }
                }
            };
        }
    })
}

fn is_description(attribute: &Attribute) -> bool {
    ["doc", "serde", "schemars", "deprecated"]
        .iter()
        .any(|name| attribute.path().is_ident(name))
}

fn describe_fields(fields: &mut Fields) -> Result<()> {
    for field in fields {
        let rules = rules(&field.attrs)?;
        field.attrs.retain(is_description);
        for rule in rules {
            let option = match rule {
                Rule::Length(minimum, maximum) => {
                    let limits = limits(minimum, maximum);
                    quote!(length(#limits))
                }
                Rule::Range(minimum, maximum) => {
                    let limits = limits(minimum, maximum);
                    quote!(range(#limits))
                }
                Rule::Email => quote!(email),
                Rule::Pattern(pattern) => quote!(regex(pattern = #pattern)),
                Rule::Required => quote!(required),
                Rule::Nested | Rule::Custom(_) => continue,
            };
            field.attrs.push(syn::parse_quote!(#[schemars(#option)]));
        }
    }
    Ok(())
}

fn limits(minimum: Option<Expr>, maximum: Option<Expr>) -> TokenStream {
    let minimum = minimum.map(|value| quote!(min = #value));
    let maximum = maximum.map(|value| quote!(max = #value));
    let options = minimum.into_iter().chain(maximum);
    quote!(#(#options),*)
}

#[cfg(test)]
mod tests {
    use super::rename;

    #[test]
    fn names_follow_the_rules_of_serde() {
        for (rule, expected) in [
            ("camelCase", "orderLineId"),
            ("PascalCase", "OrderLineId"),
            ("kebab-case", "order-line-id"),
            ("SCREAMING_SNAKE_CASE", "ORDER_LINE_ID"),
            ("snake_case", "order_line_id"),
        ] {
            assert_eq!(rename("order_line_id", rule), expected);
        }
    }
}
