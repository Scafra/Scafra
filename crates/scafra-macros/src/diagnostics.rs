use proc_macro2::{Group, Literal, TokenStream, TokenTree};
use quote::ToTokens;

/// `code` is the entry that `scafra explain` shows for the attribute. An error
/// that has its own code keeps it.
pub(crate) fn into_token_stream(
    code: &str,
    result: syn::Result<TokenStream>,
) -> proc_macro::TokenStream {
    result
        .unwrap_or_else(|error| add_code(code, error.into_compile_error()))
        .into()
}

/// What to write where an attribute has nothing. The parser only knows that
/// something is missing.
fn example(code: &str) -> Option<&'static str> {
    Some(match code {
        "SCF0210" => "write the path, for example `#[get(\"/orders\")]`",
        "SCF0211" => "write where the routes begin, for example `#[controller(\"/orders\")]`",
        "SCF0203" => "name the type that tells them apart, for example `#[qualifier(Reporting)]`",
        "SCF0215" => "write the rule, for example `#[authorize(may_read(user, order))]`",
        "SCF0216" => "name the cache, for example `#[cached(\"prices\", key = id)]`",
        _ => return None,
    })
}

/// Changes the text inside `compile_error!`, so the error keeps its place.
fn add_code(code: &str, tokens: TokenStream) -> TokenStream {
    tokens
        .into_iter()
        .map(|token| match token {
            TokenTree::Group(group) => {
                let mut changed = Group::new(group.delimiter(), add_code(code, group.stream()));
                changed.set_span(group.span());
                TokenTree::Group(changed)
            }
            TokenTree::Literal(literal) => {
                match syn::parse2::<syn::LitStr>(literal.to_token_stream()) {
                    Ok(message) => {
                        let message = message.value();
                        let message = match example(code) {
                            Some(example) if message.starts_with("unexpected end of input") => {
                                example.to_owned()
                            }
                            _ => message,
                        };
                        let message = scafra_build::with_code(code, message);
                        let mut changed = Literal::string(&message);
                        changed.set_span(literal.span());
                        TokenTree::Literal(changed)
                    }
                    Err(_) => TokenTree::Literal(literal),
                }
            }
            other => other,
        })
        .collect()
}
