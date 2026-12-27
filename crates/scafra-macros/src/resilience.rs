//! `#[retry]`, `#[circuit_breaker]`, `#[concurrency]` and `#[fallback]`.

use proc_macro2::TokenStream;
use quote::quote;
use syn::{
    parse::Parser, punctuated::Punctuated, Attribute, Error, Expr, ExprLit, FnArg, Ident,
    ImplItemFn, Lit, Meta, Pat, Path, Result, ReturnType, Token, Type,
};

use crate::{parse::milliseconds, route::is};

const NAMES: [&str; 4] = ["retry", "circuit_breaker", "concurrency", "fallback"];

/// What the four attributes of one function say together.
#[derive(Default)]
pub(crate) struct Protection {
    pub(crate) retry: Option<TokenStream>,
    circuit: Option<TokenStream>,
    concurrency: Option<TokenStream>,
    pub(crate) fallback: Option<Path>,
    pub(crate) when: Option<Expr>,
}

impl Protection {
    /// Removes the attributes, so that they do not run again.
    pub(crate) fn take(attributes: &mut Vec<Attribute>) -> Result<Self> {
        let mut protection = Self::default();
        for attribute in attributes.iter() {
            let Some(name) = NAMES.into_iter().find(|name| is(attribute, name)) else {
                continue;
            };
            let tokens = match &attribute.meta {
                Meta::List(list) => list.tokens.clone(),
                _ => TokenStream::new(),
            };
            protection
                .add(name, tokens)
                .map_err(|error| at(error, attribute))?;
        }
        attributes.retain(|attribute| !NAMES.into_iter().any(|name| is(attribute, name)));
        Ok(protection)
    }

    fn add(&mut self, name: &str, tokens: TokenStream) -> Result<()> {
        let twice = |is_set: bool| {
            if is_set {
                let message = format!("write `#[{name}]` once");
                return Err(Error::new(proc_macro2::Span::call_site(), message));
            }
            Ok(())
        };
        match name {
            "retry" => {
                twice(self.retry.is_some())?;
                self.retry = Some(self.retry_options(tokens)?);
            }
            "circuit_breaker" => {
                twice(self.circuit.is_some())?;
                self.circuit = Some(self.circuit_options(tokens)?);
            }
            "concurrency" => {
                twice(self.concurrency.is_some())?;
                let most = syn::parse2::<syn::LitInt>(tokens).map_err(|error| {
                    Error::new(error.span(), "write the number, as in `#[concurrency(20)]`")
                })?;
                at_least_one(&most)?;
                self.concurrency = Some(quote!(#most));
            }
            _ => {
                twice(self.fallback.is_some())?;
                self.fallback = Some(syn::parse2(tokens).map_err(|error| {
                    Error::new(
                        error.span(),
                        "name the function that answers instead, as in `#[fallback(last_known)]`",
                    )
                })?);
            }
        }
        Ok(())
    }

    fn retry_options(&mut self, tokens: TokenStream) -> Result<TokenStream> {
        const EXPECTED: &str =
            "expected `attempts = 3`, `delay = \"200ms\"`, `longest_delay = \"10s\"` or `when = MyError::is_temporary`";
        let (mut attempts, mut delay, mut longest) = (quote!(3), None, None);
        for (name, value) in options(tokens, EXPECTED)? {
            match name.to_string().as_str() {
                "attempts" => attempts = number(&value)?,
                "delay" => delay = Some(milliseconds(&value)?),
                "longest_delay" => longest = Some(milliseconds(&value)?),
                "when" => self.when(value)?,
                _ => return Err(Error::new(name.span(), EXPECTED)),
            }
        }
        let first = delay.unwrap_or(100);
        let longest = longest.unwrap_or(10_000).max(first);
        Ok(quote! {
            ::scafra::resilience::Retry::new(#attempts).with_delay(
                ::core::time::Duration::from_millis(#first),
                ::core::time::Duration::from_millis(#longest),
            )
        })
    }

    fn circuit_options(&mut self, tokens: TokenStream) -> Result<TokenStream> {
        const EXPECTED: &str =
            "expected `failures = 5`, `open = \"30s\"` or `when = MyError::is_temporary`";
        let (mut failures, mut open) = (quote!(5), 30_000);
        for (name, value) in options(tokens, EXPECTED)? {
            match name.to_string().as_str() {
                "failures" => failures = number(&value)?,
                "open" => open = milliseconds(&value)?,
                "when" => self.when(value)?,
                _ => return Err(Error::new(name.span(), EXPECTED)),
            }
        }
        Ok(quote! {
            ::scafra::resilience::CircuitBreaker {
                failures: #failures,
                open: ::core::time::Duration::from_millis(#open),
            }
        })
    }

    fn when(&mut self, value: Expr) -> Result<()> {
        if self.when.is_some() {
            return Err(Error::new_spanned(
                value,
                "`when` is the same for all of them, so write it once",
            ));
        }
        self.when = Some(value);
        Ok(())
    }

    /// Whether calls can be refused, so that the error must know `Rejected`.
    pub(crate) const fn refuses(&self) -> bool {
        self.circuit.is_some() || self.concurrency.is_some()
    }

    fn policy(&self) -> TokenStream {
        let option = |value: &Option<TokenStream>| match value {
            Some(value) => quote!(::core::option::Option::Some(#value)),
            None => quote!(::core::option::Option::None),
        };
        let retry = self
            .retry
            .clone()
            .unwrap_or_else(|| quote!(::scafra::resilience::Retry::NEVER));
        let (circuit, concurrency) = (option(&self.circuit), option(&self.concurrency));
        quote! {
            ::scafra::resilience::Policy {
                retry: #retry,
                circuit: #circuit,
                concurrency: #concurrency,
            }
        }
    }
}

/// Points at the attribute when the message has no place of its own.
fn at(error: Error, attribute: &Attribute) -> Error {
    let is_somewhere = error
        .span()
        .source_text()
        .is_some_and(|text| !text.is_empty());
    if is_somewhere {
        error
    } else {
        Error::new_spanned(attribute, error)
    }
}

fn options(tokens: TokenStream, expected: &str) -> Result<Vec<(Ident, Expr)>> {
    let metas = Punctuated::<Meta, Token![,]>::parse_terminated
        .parse2(tokens)
        .map_err(|error| Error::new(error.span(), expected))?;
    metas
        .into_iter()
        .map(|meta| match meta {
            Meta::NameValue(option) => Ok((option.path.require_ident()?.clone(), option.value)),
            other => Err(Error::new_spanned(other, expected)),
        })
        .collect()
}

fn number(value: &Expr) -> Result<TokenStream> {
    let Expr::Lit(ExprLit {
        lit: Lit::Int(number),
        ..
    }) = value
    else {
        return Err(Error::new_spanned(value, "write a number"));
    };
    at_least_one(number)?;
    Ok(quote!(#number))
}

fn at_least_one(number: &syn::LitInt) -> Result<()> {
    if number.base10_parse::<u32>()? == 0 {
        return Err(Error::new_spanned(number, "the number is at least 1"));
    }
    Ok(())
}

pub(crate) fn expand(kind: &str, attr: TokenStream, item: TokenStream) -> Result<TokenStream> {
    let mut input = syn::parse2::<ImplItemFn>(item)?;
    let mut protection = Protection::take(&mut input.attrs)?;
    protection.add(kind, attr)?;
    if input.sig.asyncness.is_none() {
        return Err(Error::new_spanned(
            input.sig.fn_token,
            format!("a function with `#[{kind}]` must be async"),
        ));
    }
    let ReturnType::Type(_, output) = &input.sig.output else {
        return Err(Error::new_spanned(
            &input.sig,
            format!("a function with `#[{kind}]` returns a `Result`"),
        ));
    };
    let mut has_receiver = false;
    let mut arguments = Vec::new();
    for argument in &input.sig.inputs {
        match argument {
            FnArg::Receiver(receiver) if receiver.reference.is_some() && receiver.mutability.is_none() => {
                has_receiver = true;
            }
            FnArg::Typed(typed) => match typed.pat.as_ref() {
                Pat::Ident(name) if !is_mutable_reference(&typed.ty) => {
                    arguments.push(name.ident.clone());
                }
                other => {
                    return Err(Error::new_spanned(
                        other,
                        "the function can run several times, so give each argument a name and take no `&mut`",
                    ))
                }
            },
            FnArg::Receiver(receiver) => {
                return Err(Error::new_spanned(
                    receiver,
                    "the function can run several times, so it takes `&self`",
                ))
            }
        }
    }

    let function = input.sig.ident.to_string();
    let policy = protection.policy();
    let run = if protection.refuses() {
        quote!(protect)
    } else {
        quote!(repeat)
    };
    let is_temporary = match &protection.when {
        Some(when) => quote!(|error| (#when)(error)),
        None => quote!(|_| true),
    };
    let block = &input.block;
    let answer = match &protection.fallback {
        Some(path) => {
            let call = match path.get_ident().filter(|_| has_receiver) {
                Some(method) => quote!(self.#method),
                None => quote!(#path),
            };
            quote! {
                ::core::result::Result::Err(failed) if !failed.for_good => {
                    guard.fell_back();
                    #call(#(#arguments,)* failed.error).await
                }
            }
        }
        None => TokenStream::new(),
    };
    input.block = syn::parse_quote!({
        let guard = ::scafra::resilience::guard(
            ::core::concat!(::core::module_path!(), "::", #function),
            #policy,
        );
        let result = guard
            .#run(
                guard.policy().retry,
                || {
                    #(let #arguments = ::core::clone::Clone::clone(&#arguments);)*
                    ::scafra::measure::returning::<#output, _>(async move #block)
                },
                #is_temporary,
            )
            .await;
        match result {
            ::core::result::Result::Ok(value) => ::core::result::Result::Ok(value),
            #answer
            ::core::result::Result::Err(failed) => ::core::result::Result::Err(failed.error),
        }
    });
    Ok(quote! {
        #[allow(clippy::clone_on_copy, clippy::redundant_closure_call)]
        #input
    })
}

fn is_mutable_reference(ty: &Type) -> bool {
    matches!(ty, Type::Reference(reference) if reference.mutability.is_some())
}
