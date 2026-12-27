//! `#[tool]`: a function that AI agents can call.

use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::{Error, ItemFn, LitStr, Result, ReturnType, Type};

use crate::{
    functions::{argument_types, require_plain_function},
    parse::take_argument_qualifiers,
};

pub(crate) fn expand(attr: TokenStream, item: TokenStream) -> Result<TokenStream> {
    let options = scafra_build::ToolOptions::parse(attr)?;
    let mut input = syn::parse2::<ItemFn>(item)?;
    require_plain_function(&input, "tool")?;
    if input.sig.asyncness.is_none() {
        return Err(Error::new_spanned(
            input.sig.fn_token,
            "a `#[tool]` function must be async",
        ));
    }
    let text = crate::validate::documentation(&input.attrs);
    if text.trim().is_empty() {
        return Err(Error::new_spanned(
            &input.sig.ident,
            "write a comment with `///` above the function; it tells agents what the tool is for",
        ));
    }
    let qualifiers = take_argument_qualifiers(&mut input.sig)?;
    let types = argument_types(&input)?;
    let Some((Type::Reference(given), others)) = types.split_first() else {
        return Err(Error::new_spanned(
            &input.sig,
            "the first argument is what the agent sends, for example `order: &OrderNumber`, or `_: &Nothing`",
        ));
    };
    let given = &given.elem;
    let ident = &input.sig.ident;
    let name = options
        .name
        .as_ref()
        .map_or(ident.to_string(), LitStr::value);
    let output = match &input.sig.output {
        ReturnType::Default => quote!(()),
        ReturnType::Type(_, ty) => quote!(#ty),
    };
    let scafra_build::ToolOptions {
        read_only,
        destructive,
        idempotent,
        roles,
        scopes,
        ..
    } = &options;
    let companion = format_ident!("__scafra_handler_{ident}");
    let names = (0..others.len())
        .map(|index| format_ident!("argument_{index}"))
        .collect::<Vec<_>>();
    Ok(quote! {
        #input
        #qualifiers

        #[doc(hidden)]
        #[allow(private_interfaces, non_snake_case, dead_code)]
        pub(crate) fn #companion(
            _name: &'static str,
            (tools, #(#names,)*): (::scafra_mcp::Tools, #(#others,)*),
        ) {
            #[allow(unused_imports)]
            use ::scafra_mcp::__private::probe::{Checked as _, Known as _, Probe, Unchecked as _, Unknown as _};
            tools.register::<#given, _, _, _>(
                ::scafra_mcp::__private::Function {
                    name: #name,
                    text: #text,
                    hints: ::scafra_mcp::Hints {
                        read_only: #read_only,
                        destructive: #destructive,
                        idempotent: #idempotent,
                    },
                    roles: &[#(#roles),*],
                    scopes: &[#(#scopes),*],
                },
                (&Probe::<#output>::new()).output(),
                (&Probe::<#given>::new()).check(),
                move |given: ::std::sync::Arc<#given>| {
                    #(let #names = ::core::clone::Clone::clone(&#names);)*
                    async move { #ident(&*given #(, #names)*).await }
                },
            );
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn problem(attr: TokenStream, item: TokenStream) -> String {
        expand(attr, item).unwrap_err().to_string()
    }

    #[test]
    fn mistakes_have_an_explanation() {
        let silent = problem(
            quote!(),
            quote!(
                async fn find(given: &Number) {}
            ),
        );
        assert!(silent.contains("what the tool is for"), "{silent}");
        let empty = problem(
            quote!(),
            quote!(
                #[doc = "Finds."]
                async fn find() {}
            ),
        );
        assert!(empty.contains("what the agent sends"), "{empty}");
        let good = quote!(
            #[doc = "Finds."]
            async fn find(given: &Number) {}
        );
        let unknown = problem(quote!(readonly), good.clone());
        assert!(unknown.contains("read_only"), "{unknown}");
        let both = problem(quote!(read_only, destructive), good.clone());
        assert!(both.contains("changes nothing"), "{both}");
        let name = problem(quote!(name = "find order"), good.clone());
        assert!(name.contains("letters"), "{name}");
        assert!(expand(quote!(read_only, roles("clerk")), good).is_ok());
    }
}
