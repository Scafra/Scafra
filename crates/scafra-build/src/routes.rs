//! Finds routes that collide before the application is started.

use std::collections::BTreeMap;

use syn::{
    punctuated::Punctuated, spanned::Spanned, Attribute, Ident, ImplItem, Item, LitInt, LitStr,
    Token,
};

use crate::{
    model::SourceFile,
    parser::{find_attribute, ROUTE_ATTRIBUTES},
    types::{has_cfg_test, scopes},
};

#[derive(Clone)]
struct Route {
    handler: String,
    source: String,
    path: String,
}

pub(crate) fn check_route_conflicts(files: &[SourceFile]) -> Vec<String> {
    let scopes = scopes(files);
    let mut prefixes = BTreeMap::<(String, String), (String, u32)>::new();
    for scope in &scopes {
        for item in scope.items {
            if let Item::Struct(item) = item {
                if let Some(prefix) =
                    find_attribute(&item.attrs, "controller").and_then(controller_prefix)
                {
                    prefixes.insert((scope.module.clone(), item.ident.to_string()), prefix);
                }
            }
        }
    }

    let mut seen = BTreeMap::<(String, String), Route>::new();
    let mut names = BTreeMap::<String, Route>::new();
    let mut errors = Vec::new();
    let mut add = |attributes: &[Attribute],
                   prefix: &(String, u32),
                   handler: String,
                   label: &str| {
        let (prefix, version) = prefix;
        let mut versions = attributes
            .iter()
            .filter(|attribute| attribute.path().is_ident("version"))
            .filter_map(|attribute| {
                attribute
                    .parse_args_with(Punctuated::<LitInt, Token![,]>::parse_terminated)
                    .ok()
            })
            .flatten()
            .filter_map(|version| version.base10_parse::<u32>().ok())
            .collect::<Vec<_>>();
        if versions.is_empty() {
            versions.push(*version);
        }
        for (name, version) in ROUTE_ATTRIBUTES
            .iter()
            .flat_map(|name| versions.iter().map(move |version| (name, *version)))
        {
            for attribute in attributes.iter().filter(|a| a.path().is_ident(name)) {
                let Ok(path) = attribute.parse_args::<LitStr>() else {
                    continue;
                };
                let path = in_version(join(prefix, &path.value()), version);
                let route = Route {
                    handler: handler.clone(),
                    source: format!("{label}:{}", attribute.span().start().line),
                    path: path.clone(),
                };
                let method = name.to_ascii_uppercase();
                let key = (method.clone(), pattern(&path));
                if let Some(first) = seen.get(&key) {
                    let detail = if first.path == route.path {
                        String::new()
                    } else {
                        format!(
                            " (`{}` and `{}` match the same requests)",
                            first.path, route.path
                        )
                    };
                    errors.push(crate::with_code("SCF0120", format!(
                        "Scafra route {method} {path} is declared twice{detail}: `{}` at {} and `{}` at {}",
                        first.handler, first.source, route.handler, route.source
                    )));
                    continue;
                }
                match names.get(&key.1) {
                    Some(first) if first.path != route.path => {
                        errors.push(crate::with_code("SCF0120", format!(
                            "Scafra routes {} and {method} {path} name the same part of the address differently; use one name: `{}` at {} and `{}` at {}",
                            first.path, first.handler, first.source, route.handler, route.source
                        )));
                    }
                    Some(_) => {}
                    None => {
                        names.insert(key.1.clone(), route.clone());
                    }
                }
                seen.insert(key, route);
            }
        }
    };

    for scope in &scopes {
        for item in scope.items {
            match item {
                Item::Fn(function) if !has_cfg_test(&function.attrs) => add(
                    &function.attrs,
                    &("/".to_owned(), 0),
                    function.sig.ident.to_string(),
                    scope.source_label,
                ),
                Item::Impl(block) if find_attribute(&block.attrs, "routes").is_some() => {
                    let syn::Type::Path(owner) = block.self_ty.as_ref() else {
                        continue;
                    };
                    let Some(owner) = owner.path.get_ident() else {
                        continue;
                    };
                    let Some(prefix) = prefixes.get(&(scope.module.clone(), owner.to_string()))
                    else {
                        continue;
                    };
                    for item in &block.items {
                        if let ImplItem::Fn(method) = item {
                            add(
                                &method.attrs,
                                prefix,
                                format!("{owner}::{}", method.sig.ident),
                                scope.source_label,
                            );
                        }
                    }
                }
                _ => {}
            }
        }
    }
    errors
}

/// As the route macros write it: `/v2/orders`, or where `{version}` stands.
fn in_version(path: String, version: u32) -> String {
    if version == 0 {
        path
    } else if path.contains("{version}") {
        path.replacen("{version}", &format!("v{version}"), 1)
    } else {
        format!("/v{version}{path}")
    }
}

/// The path of a controller and its version, or zero.
fn controller_prefix(attribute: &Attribute) -> Option<(String, u32)> {
    attribute
        .parse_args_with(|input: syn::parse::ParseStream<'_>| {
            let prefix: LitStr = input.parse()?;
            let mut version = 0;
            while !input.is_empty() {
                if input.peek(Ident) && input.peek2(Token![=]) && input.peek3(LitInt) {
                    let name: Ident = input.parse()?;
                    input.parse::<Token![=]>()?;
                    let number: LitInt = input.parse()?;
                    if name == "version" {
                        version = number.base10_parse()?;
                    }
                } else {
                    input.parse::<proc_macro2::TokenTree>()?;
                }
            }
            Ok((prefix.value(), version))
        })
        .ok()
}

fn join(prefix: &str, path: &str) -> String {
    let prefix = prefix.trim_end_matches('/');
    let path = path.trim_start_matches('/');
    match (prefix.is_empty(), path.is_empty()) {
        (true, true) => "/".to_owned(),
        (true, false) => format!("/{path}"),
        (false, true) => prefix.to_owned(),
        (false, false) => format!("{prefix}/{path}"),
    }
}

/// `/orders/{id}` and `/orders/{order}` are the same route.
fn pattern(path: &str) -> String {
    path.split('/')
        .map(|segment| {
            if segment.starts_with("{*") {
                "{*}"
            } else if segment.starts_with('{') && segment.ends_with('}') {
                "{}"
            } else {
                segment
            }
        })
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn errors(source: &str) -> Vec<String> {
        let syntax = syn::parse_str(source).expect("the source should parse");
        check_route_conflicts(&[SourceFile {
            module_path: Vec::new(),
            source_label: "src/main.rs".to_owned(),
            syntax,
        }])
    }

    #[test]
    fn one_part_of_an_address_has_one_name() {
        let found = errors(
            "#[get(\"/a/{id}\")] fn a() {}
             #[delete(\"/a/{name}\")] fn b() {}
             #[get(\"/a/{name}/more\")] fn c() {}",
        );
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].contains("name the same part of the address differently"));
        assert!(
            errors("#[get(\"/a/{id}\")] fn a() {} #[delete(\"/a/{id}\")] fn b() {}").is_empty()
        );
        assert_eq!(
            errors("#[get(\"/a/{id}\")] fn a() {} #[get(\"/a/{x}\")] fn b() {}").len(),
            1
        );
    }
}
