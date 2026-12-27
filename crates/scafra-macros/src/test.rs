//! `#[scafra::test]` starts the application for one test.

use proc_macro2::TokenStream;
use quote::quote;
use syn::{
    parenthesized,
    parse::{Parse, ParseStream},
    punctuated::Punctuated,
    Error, Expr, Ident, ItemFn, LitStr, Result, Token,
};

#[derive(Default)]
struct TestOptions {
    replace: Vec<Expr>,
    config: Vec<(LitStr, Expr)>,
    /// Requests go over a real port.
    server: bool,
}

impl Parse for TestOptions {
    fn parse(input: ParseStream<'_>) -> Result<Self> {
        let mut options = Self::default();
        while !input.is_empty() {
            let name: Ident = input.parse()?;
            if name == "server" {
                options.server = true;
                if !input.is_empty() {
                    input.parse::<Token![,]>()?;
                }
                continue;
            }
            let content;
            parenthesized!(content in input);
            if name == "replace" {
                options
                    .replace
                    .extend(Punctuated::<Expr, Token![,]>::parse_terminated(&content)?);
            } else if name == "config" {
                while !content.is_empty() {
                    let key: LitStr = content.parse()?;
                    content.parse::<Token![=]>()?;
                    options.config.push((key, content.parse()?));
                    if !content.is_empty() {
                        content.parse::<Token![,]>()?;
                    }
                }
            } else {
                return Err(Error::new_spanned(
                    name,
                    "expected `replace(fake_orders)`, `config(\"key\" = \"value\")` or `server`",
                ));
            }
            if !input.is_empty() {
                input.parse::<Token![,]>()?;
            }
        }
        Ok(options)
    }
}

/// `app: TestApp`, and components in the same way as another component would
/// take them. The second part is what the graph has to keep for the test.
fn test_arguments(signature: &mut syn::Signature) -> Result<(Vec<TokenStream>, Vec<TokenStream>)> {
    let mut wanted = Vec::new();
    let arguments = signature
        .inputs
        .iter_mut()
        .map(|argument| {
            let syn::FnArg::Typed(argument) = argument else {
                return Err(Error::new_spanned(argument, "a test is not a method"));
            };
            let mut qualifier = quote!(());
            for attribute in std::mem::take(&mut argument.attrs) {
                if attribute.path().is_ident("qualifier") {
                    let marker: syn::Path = attribute.parse_args()?;
                    qualifier = quote!(#marker);
                } else {
                    argument.attrs.push(attribute);
                }
            }
            let ty = &*argument.ty;
            let is_app = matches!(ty, syn::Type::Path(path)
                if path.path.segments.last().is_some_and(|last| last.ident == "TestApp"));
            Ok(if is_app {
                quote!(::core::clone::Clone::clone(&app))
            } else {
                wanted.push(quote!(overrides.wanted.add::<(#ty,), #qualifier>();));
                quote!(app.argument::<#ty, #qualifier>())
            })
        })
        .collect::<Result<_>>()?;
    Ok((arguments, wanted))
}

pub(crate) fn expand_test(attr: TokenStream, item: TokenStream) -> Result<TokenStream> {
    let options = syn::parse2::<TestOptions>(attr)?;
    let mut input = syn::parse2::<ItemFn>(item)?;
    if input.sig.asyncness.is_none() {
        return Err(Error::new_spanned(
            input.sig.fn_token,
            "a `#[scafra::test]` function must be async",
        ));
    }
    let name = input.sig.ident.clone();
    let output = input.sig.output.clone();
    let test_attributes = std::mem::take(&mut input.attrs);
    input.vis = syn::Visibility::Inherited;
    let (arguments, wanted) = test_arguments(&mut input.sig)?;
    let start = match arguments.len() {
        0 if options.replace.is_empty() && options.config.is_empty() && !options.server => quote! {
            ::scafra::test::block_on(#name())
        },
        _ => {
            let replacements = options.replace.iter().map(|value| {
                let value = match value {
                    // A function that makes the value.
                    Expr::Path(path) => quote!(#path()),
                    other => quote!(#other),
                };
                quote!(::scafra::core::Replace::replace(&mut overrides, #value);)
            });
            let settings = options
                .config
                .iter()
                .map(|(key, value)| quote!((#key, ::std::string::ToString::to_string(&#value))));
            let server = options.server;
            quote! {
                ::scafra::test::block_on(::std::boxed::Box::pin(async {
                    #[allow(unused_mut)]
                    let mut overrides = crate::__scafra_graph::Overrides::default();
                    #(#wanted)*
                    #(#replacements)*
                    let context = ::scafra::test::context(
                        env!("CARGO_MANIFEST_DIR"),
                        ::std::vec![#(#settings),*],
                    );
                    let application = ::core::clone::Clone::clone(&context);
                    ::scafra::test::within(&application, ::std::boxed::Box::pin(async {
                        let app = ::scafra::test::start(
                            ::core::clone::Clone::clone(&context),
                            crate::__scafra_graph::check_settings(&context),
                            ::std::boxed::Box::pin(crate::__scafra_graph::boot(context, overrides)),
                            #server,
                        )
                        .await;
                        let stop = app.stopper();
                        let result = #name(#(#arguments),*).await;
                        stop.stop().await;
                        result
                    }))
                    .await
                }))
            }
        }
    };
    Ok(quote! {
        #(#test_attributes)*
        #[::core::prelude::v1::test]
        fn #name() #output {
            #input
            #start
        }
    })
}
