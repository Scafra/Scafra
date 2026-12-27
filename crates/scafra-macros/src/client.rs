//! `#[http_client]` on a trait writes an implementation that calls a service.

use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::{
    ext::IdentExt, Error, FnArg, ItemTrait, LitStr, Pat, Result, ReturnType, TraitItem, TraitItemFn,
};

use crate::{
    resilience::Protection,
    route::{is, RouteAttributes},
};

pub(crate) fn expand(attr: TokenStream, mut item: ItemTrait) -> Result<TokenStream> {
    let options = scafra_build::ClientOptions::parse(attr)?;
    if !item.generics.params.is_empty() {
        return Err(Error::new_spanned(
            &item.generics,
            "an HTTP client cannot be generic",
        ));
    }
    let name = item.ident.clone();
    let visibility = item.vis.clone();
    let client = options.name.unwrap_or_else(|| {
        LitStr::new(
            &crate::functions::snake_case(&name.to_string()),
            name.span(),
        )
    });
    let url = match options.url {
        Some(url) => quote!(::core::option::Option::Some(#url)),
        None => quote!(::core::option::Option::None),
    };
    let mut markers = Vec::new();
    for attribute in item
        .attrs
        .iter()
        .filter(|attribute| is(attribute, "qualifier"))
    {
        markers.push(attribute.parse_args()?);
    }
    item.attrs.retain(|attribute| !is(attribute, "qualifier"));
    let markers = crate::parse::use_markers(&markers);
    let mut methods = Vec::new();
    for member in &mut item.items {
        if let TraitItem::Fn(method) = member {
            methods.extend(expand_method(method)?);
        }
    }
    item.supertraits
        .push(syn::parse_quote!(::core::marker::Send));
    item.supertraits
        .push(syn::parse_quote!(::core::marker::Sync));
    let implementation = format_ident!("{name}Http");
    let documentation = format!("[`{name}`] over HTTP. Written by `#[http_client]`.");
    Ok(quote! {
        #[::scafra_client::__private::async_trait]
        #item
        #markers

        #[doc = #documentation]
        #[derive(Clone)]
        #visibility struct #implementation {
            client: ::scafra_client::Client,
        }

        impl #implementation {
            pub fn new(
                clients: ::scafra_client::Clients,
            ) -> ::core::result::Result<Self, ::scafra_client::ClientError> {
                ::core::result::Result::Ok(Self { client: clients.client(#client, #url)? })
            }
        }

        #[::scafra_client::__private::async_trait]
        impl #name for #implementation {
            #(#methods)*
        }

        ::scafra::core::__private::inventory::submit! {
            ::scafra::core::ComponentRegistration {
                name: stringify!(#implementation),
                kind: ::scafra::core::ComponentKind::Service,
            }
        }
    })
}

/// `None` for a method with a body of its own.
fn expand_method(method: &mut TraitItemFn) -> Result<Option<TokenStream>> {
    let protection = Protection::take(&mut method.attrs)?;
    let attributes = RouteAttributes::take(&mut method.attrs)?;
    if method.default.is_some() {
        if attributes.routes.is_empty() {
            return Ok(None);
        }
        return Err(Error::new_spanned(
            &method.sig,
            "a method that calls the service cannot also have a body",
        ));
    }
    let [route] = attributes.routes.as_slice() else {
        return Err(Error::new_spanned(
            &method.sig,
            "add one route, such as `#[get(\"/payments/{id}\")]`, or a body",
        ));
    };
    if !attributes.layers.is_empty() || protection.refuses() || protection.when.is_some() {
        return Err(Error::new_spanned(
            &method.sig,
            "on a method of a client use `#[retry]`, `#[fallback]`, `#[version]` and `#[limits(timeout = \"2s\")]`; the rest is in the configuration of the client",
        ));
    }
    let route = match attributes.versions.as_slice() {
        [] => route.path.clone(),
        [version] => route_in(route, *version),
        _ => {
            return Err(Error::new_spanned(
                &method.sig,
                "a client calls one version",
            ))
        }
    };
    let verb = attributes.routes[0].method_literal();
    let verb = format_ident!("{}", verb.value());
    if method.sig.asyncness.is_none() || matches!(method.sig.output, ReturnType::Default) {
        return Err(Error::new_spanned(
            &method.sig,
            "a method of a client is async and returns a `Result`, such as `Result<Json<Payment>, ClientError>`",
        ));
    }
    let names = path_names(&route.value());
    let mut steps = Vec::new();
    let mut arguments = Vec::new();
    for argument in method.sig.inputs.iter().skip(1) {
        let FnArg::Typed(typed) = argument else {
            continue;
        };
        let Pat::Ident(name) = typed.pat.as_ref() else {
            return Err(Error::new_spanned(
                &typed.pat,
                "give the argument a name, as in `payment: Json<NewPayment>`",
            ));
        };
        let name = &name.ident;
        let written = name.unraw().to_string();
        let is_wrapped = matches!(typed.ty.as_ref(), syn::Type::Path(path)
            if path.path.segments.last().is_some_and(|segment| segment.ident == "Path"));
        steps.push(if names.contains(&written) && !is_wrapped {
            quote!(let call = call.path_value(#written, &#name)?;)
        } else {
            quote!(let call = ::scafra_client::Argument::add_to(#name, call)?;)
        });
        arguments.push(name.clone());
    }
    if !matches!(method.sig.inputs.first(), Some(FnArg::Receiver(_))) {
        return Err(Error::new_spanned(
            &method.sig,
            "the first argument is `&self`",
        ));
    }
    if let Some(retry) = &protection.retry {
        steps.push(quote!(let call = call.retry(#retry);));
    }
    if let Some(timeout) = attributes.limits.as_ref().and_then(|limits| limits.timeout) {
        steps.push(quote! {
            let call = call.timeout(::core::time::Duration::from_millis(#timeout));
        });
    }
    let (kept, answer) = match &protection.fallback {
        Some(path) => {
            let copies = (0..arguments.len())
                .map(|index| format_ident!("kept_{index}"))
                .collect::<Vec<_>>();
            let call = match path.get_ident() {
                Some(method) => quote!(self.#method),
                None => quote!(#path),
            };
            (
                quote!(#(let #copies = ::core::clone::Clone::clone(&#arguments);)*),
                quote! {
                    ::core::result::Result::Err(error) if error.is_temporary() => {
                        self.client.fell_back();
                        #call(#(#copies,)* error).await
                    }
                },
            )
        }
        None => (TokenStream::new(), TokenStream::new()),
    };
    let signature = &method.sig;
    let lints = quote!(#[allow(clippy::clone_on_copy, clippy::too_many_arguments)]);
    Ok(Some(quote! {
        #lints
        #signature {
            #kept
            let answer: ::core::result::Result<_, ::scafra_client::ClientError> = async {
                let call = self.client.call(::scafra_client::Method::#verb, #route);
                #(#steps)*
                call.send().await
            }
            .await;
            match answer {
                #answer
                answer => ::scafra_client::Returned::read(answer),
            }
        }
    }))
}

fn route_in(route: &crate::route::Route, version: u32) -> LitStr {
    route.in_version(version).path
}

/// `/a/{id}/{*rest}` has `id` and `rest`.
fn path_names(path: &str) -> Vec<String> {
    path.split('{')
        .skip(1)
        .filter_map(|part| part.split_once('}'))
        .map(|(name, _)| name.trim_start_matches('*').to_owned())
        .collect()
}
