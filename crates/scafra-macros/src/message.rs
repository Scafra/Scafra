//! `#[derive(Message)]` and `#[on_message]`.

use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::{
    parse::{Parse, ParseStream},
    DeriveInput, Error, Ident, ItemFn, LitStr, Result, Token, Type,
};

use crate::{
    functions::{argument_types, require_plain_function},
    parse::take_argument_qualifiers,
};

/// `#[message("orders.placed", key = id)]`.
struct MessageAttribute {
    topic: LitStr,
    key: Option<Ident>,
}

impl Parse for MessageAttribute {
    fn parse(input: ParseStream<'_>) -> Result<Self> {
        let topic = input.parse::<LitStr>()?;
        let mut key = None;
        while input.parse::<Option<Token![,]>>()?.is_some() && !input.is_empty() {
            let name = input.parse::<Ident>()?;
            if name != "key" {
                return Err(Error::new(name.span(), "expected `key = <field>`"));
            }
            input.parse::<Token![=]>()?;
            key = Some(input.parse()?);
        }
        if !input.is_empty() {
            return Err(input.error("expected `key = <field>`"));
        }
        Ok(Self { topic, key })
    }
}

pub(crate) fn expand_message(input: DeriveInput) -> Result<TokenStream> {
    let attribute = input
        .attrs
        .iter()
        .find(|attribute| attribute.path().is_ident("message"))
        .ok_or_else(|| {
            Error::new_spanned(
                &input.ident,
                "say where it is sent, for example `#[message(\"orders.placed\")]`",
            )
        })?;
    let MessageAttribute { topic, key } = attribute.parse_args()?;
    let text = topic.value();
    let is_name = !text.is_empty()
        && text.len() <= 100
        && !text.starts_with('.')
        && !text.ends_with('.')
        && !text.contains("..")
        && text.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"._-".contains(&byte)
        });
    if !is_name {
        return Err(Error::new(
            topic.span(),
            "a topic has small letters, digits, `.`, `_` and `-`, as in `orders.placed`",
        ));
    }
    if text.ends_with(".dead") {
        return Err(Error::new(
            topic.span(),
            "topics that end with `.dead` are for messages that could not be handled",
        ));
    }
    let key = key.map(|key| {
        quote! {
            fn key(&self) -> ::core::option::Option<::std::string::String> {
                ::core::option::Option::Some(::std::string::ToString::to_string(&self.#key))
            }
        }
    });
    let name = &input.ident;
    let (generics, arguments, bounds) = input.generics.split_for_impl();
    let title = name.to_string();
    let text = crate::validate::documentation(&input.attrs);
    // A type with parameters is many messages.
    let description = input
        .generics
        .params
        .is_empty()
        .then(|| quote!(::scafra_messaging::__describe_message!(#name, #title, #text);));
    Ok(quote! {
        #description

        impl #generics ::scafra_messaging::Message for #name #arguments #bounds {
            const TOPIC: &'static str = #topic;
            #key
        }
    })
}

/// `#[on_message]`. The first argument is a reference to the message.
pub(crate) fn expand_on_message(attr: TokenStream, item: TokenStream) -> Result<TokenStream> {
    let options = scafra_build::MessageOptions::parse(attr)?;
    let mut input = syn::parse2::<ItemFn>(item)?;
    require_plain_function(&input, "on_message")?;
    if input.sig.asyncness.is_none() {
        return Err(Error::new_spanned(
            input.sig.fn_token,
            "an `#[on_message]` function must be async",
        ));
    }
    let qualifiers = take_argument_qualifiers(&mut input.sig)?;
    let types = argument_types(&input)?;
    let Some((Type::Reference(message), others)) = types.split_first() else {
        return Err(Error::new_spanned(
            &input.sig,
            "the first argument is the message, for example `order: &OrderPlaced`",
        ));
    };
    let message = &message.elem;
    let name = &input.sig.ident;
    let consumer = options
        .name
        .as_ref()
        .map_or(name.to_string(), LitStr::value);
    let option = |value: Option<TokenStream>| match value {
        Some(value) => quote!(::core::option::Option::Some(#value)),
        None => quote!(::core::option::Option::None),
    };
    let group = option(options.group.map(|group| quote!(#group)));
    let retries = option(options.retries.map(|retries| quote!(#retries)));
    let concurrency = options
        .concurrency
        .map_or(quote!(1), |concurrency| quote!(#concurrency));
    let once = options.once;
    let needs_outbox = once.then(|| quote!(::scafra_messaging::__require_outbox!();));
    let companion = format_ident!("__scafra_handler_{name}");
    let names = (0..others.len())
        .map(|index| format_ident!("argument_{index}"))
        .collect::<Vec<_>>();
    let text = crate::validate::documentation(&input.attrs);
    Ok(quote! {
        #input
        #qualifiers
        ::scafra_messaging::__describe_listener!(#message, #consumer, #group, #text);
        #needs_outbox

        #[doc(hidden)]
        #[allow(private_interfaces, non_snake_case, dead_code)]
        pub(crate) fn #companion(
            _name: &'static str,
            (messages, #(#names,)*): (::scafra_messaging::Messages, #(#others,)*),
        ) {
            messages.register::<#message>(
                ::scafra_messaging::__private::Function {
                    name: #consumer,
                    group: #group,
                    concurrency: #concurrency,
                    retries: #retries,
                    once: #once,
                },
                move |message: ::std::sync::Arc<#message>| {
                    #(let #names = ::core::clone::Clone::clone(&#names);)*
                    ::scafra::core::__private::boxed_hook(async move {
                        ::scafra::core::__private::HookOutput::into_hook_result(
                            #name(&*message #(, #names)*).await,
                        )
                    })
                },
            );
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_topic_is_a_name_that_every_broker_takes() {
        let expand = |input: TokenStream| expand_message(syn::parse2(input).unwrap());
        let good = expand(quote! {
            #[message("orders.placed", key = id)]
            struct OrderPlaced { id: i64 }
        });
        assert!(good.unwrap().to_string().contains("self . id"));
        for topic in ["", "Orders", "a b", "a..b", ".a", "a.dead", "a/b"] {
            let bad = expand(quote!(
                #[message(#topic)]
                struct Bad;
            ));
            assert!(bad.is_err(), "{topic}");
        }
        let missing = expand(quote!(
            struct Bad;
        ))
        .unwrap_err();
        assert!(missing.to_string().contains("where it is sent"));
    }

    #[test]
    fn a_function_takes_the_message_first() {
        let error = expand_on_message(
            quote!(),
            quote!(
                async fn f(stock: Arc<Stock>) {}
            ),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("the first argument is the message"));
        let error = expand_on_message(
            quote!(retries = "x"),
            quote!(
                async fn f(m: &M) {}
            ),
        );
        assert!(error.is_err());
    }
}
