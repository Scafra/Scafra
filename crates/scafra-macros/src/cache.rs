//! `#[cached]`, `#[cache_put]` and `#[cache_evict]`.

use proc_macro2::TokenStream;
use quote::quote;
use syn::{
    parse::{Parse, ParseStream},
    Error, Expr, FnArg, Ident, ImplItemFn, LitStr, Pat, Result, ReturnType, Token, Type,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Cached,
    Put,
    Evict,
}

struct Options {
    name: LitStr,
    key: Option<Expr>,
    all: bool,
}

impl Parse for Options {
    fn parse(input: ParseStream<'_>) -> Result<Self> {
        let expected = |error: Error| {
            Error::new(
                error.span(),
                "expected the name of the cache and perhaps a key, as in `\"prices\", key = item`",
            )
        };
        let name = input.parse::<LitStr>().map_err(expected)?;
        let (mut key, mut all) = (None, false);
        if input.parse::<Option<Token![,]>>()?.is_some() && !input.is_empty() {
            let option = input.parse::<Ident>().map_err(expected)?;
            if option == "key" {
                input.parse::<Token![=]>().map_err(expected)?;
                key = Some(input.parse()?);
            } else if option == "all" {
                all = true;
            } else {
                return Err(expected(Error::new(option.span(), "")));
            }
            input.parse::<Option<Token![,]>>()?;
        }
        Ok(Self { name, key, all })
    }
}

pub(crate) fn expand(kind: Kind, attr: TokenStream, item: TokenStream) -> Result<TokenStream> {
    let options = syn::parse2::<Options>(attr)?;
    let mut input = syn::parse2::<ImplItemFn>(item)?;
    if input.sig.asyncness.is_none() {
        return Err(Error::new_spanned(
            input.sig.fn_token,
            "a function that uses a cache must be async",
        ));
    }
    if options.all && kind != Kind::Evict {
        return Err(Error::new_spanned(
            &options.name,
            "only `#[cache_evict]` can have `all`",
        ));
    }
    let output = match &input.sig.output {
        ReturnType::Type(_, ty) => quote!(#ty),
        ReturnType::Default => quote!(()),
    };
    let is_result = matches!(&input.sig.output, ReturnType::Type(_, ty)
        if matches!(ty.as_ref(), Type::Path(path) if path.path.segments.last()
            .is_some_and(|segment| segment.ident.to_string().ends_with("Result"))));
    if kind != Kind::Evict && output.to_string() == "()" {
        return Err(Error::new_spanned(
            &input.sig,
            "the function answers nothing that can be remembered",
        ));
    }
    let name = &options.name;
    // The key is made before the function gets its arguments.
    let key = match &options.key {
        Some(key) => quote!(#key),
        None => {
            let names = arguments(&input)?;
            quote!((#(&#names,)*))
        }
    };
    let key = quote!(::scafra_cache::__private::Key::of(&(#key)));
    let block = &input.block;
    let work = quote!(::scafra::measure::returning::<#output, _>(async move #block));
    let private = quote!(::scafra_cache::__private);
    let body = match kind {
        Kind::Cached => {
            let cached = if is_result {
                quote!(cached)
            } else {
                quote!(cached_value)
            };
            quote!({
                let key = #key;
                #private::#cached(#name, key, #work).await
            })
        }
        Kind::Put | Kind::Evict => {
            let change = match kind {
                Kind::Put => quote!(#private::put(#name, key, value).await;),
                _ if options.all => quote!(#private::clear(#name).await;),
                _ => quote!(#private::evict(#name, key).await;),
            };
            let key = (!options.all).then(|| quote!(let key = #key;));
            let change = if is_result {
                quote! {
                    if let ::core::result::Result::Ok(value) = &result {
                        let _ = value;
                        #change
                    }
                }
            } else {
                quote! {
                    let value = &result;
                    let _ = value;
                    #change
                }
            };
            quote!({
                #key
                let result = #work.await;
                #change
                result
            })
        }
    };
    input.block = syn::parse2(body)?;
    Ok(quote! {
        #[allow(clippy::let_unit_value, clippy::let_underscore_untyped)]
        #input
    })
}

fn arguments(input: &ImplItemFn) -> Result<Vec<Ident>> {
    input
        .sig
        .inputs
        .iter()
        .filter_map(|argument| match argument {
            FnArg::Receiver(_) => None,
            FnArg::Typed(typed) => Some(match typed.pat.as_ref() {
                Pat::Ident(name) => Ok(name.ident.clone()),
                other => Err(Error::new_spanned(
                    other,
                    "say what the key is, as in `key = item`",
                )),
            }),
        })
        .collect()
}
