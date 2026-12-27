//! `#[cfg(...)]` on components.
//!
//! A procedural macro cannot ask which features are selected. The macros
//! therefore let the compiler answer first and pass the answers on.

use std::collections::BTreeMap;

use syn::{Attribute, Item, Meta};

use crate::model::SourceFile;

/// Each condition as it is written, and whether it holds.
pub type CfgAnswers = BTreeMap<String, bool>;

fn predicate(attribute: &Attribute) -> Option<String> {
    match &attribute.meta {
        Meta::List(list) if list.path.is_ident("cfg") => Some(list.tokens.to_string()),
        _ => None,
    }
    // The application graph never contains test code.
    .filter(|predicate| predicate != "test")
}

fn attributes(item: &Item) -> &[Attribute] {
    match item {
        Item::Const(item) => &item.attrs,
        Item::Enum(item) => &item.attrs,
        Item::Fn(item) => &item.attrs,
        Item::Impl(item) => &item.attrs,
        Item::Macro(item) => &item.attrs,
        Item::Mod(item) => &item.attrs,
        Item::Static(item) => &item.attrs,
        Item::Struct(item) => &item.attrs,
        Item::Trait(item) => &item.attrs,
        Item::Type(item) => &item.attrs,
        Item::Union(item) => &item.attrs,
        Item::Use(item) => &item.attrs,
        _ => &[],
    }
}

fn collect(items: &[Item], found: &mut CfgAnswers) {
    for item in items {
        for predicate in attributes(item).iter().filter_map(predicate) {
            found.entry(predicate).or_insert(true);
        }
        if let Item::Mod(syn::ItemMod {
            content: Some((_, items)),
            ..
        }) = item
        {
            collect(items, found);
        }
    }
}

/// Every condition on an item in the source.
pub(crate) fn predicates(files: &[SourceFile]) -> Vec<String> {
    let mut found = CfgAnswers::new();
    for file in files {
        collect(&file.syntax.items, &mut found);
    }
    found.into_keys().collect()
}

/// Removes what the compiler will remove, including the files of modules that
/// are not selected.
pub(crate) fn remove_unselected(files: &mut Vec<SourceFile>, answers: &CfgAnswers) {
    // The compiler and this crate put the spaces in different places.
    let bare = |text: &str| text.split_whitespace().collect::<String>();
    let answers = answers
        .iter()
        .map(|(predicate, holds)| (bare(predicate), *holds))
        .collect::<CfgAnswers>();
    let holds = |item: &Item| {
        attributes(item)
            .iter()
            .filter_map(predicate)
            .all(|predicate| answers.get(&bare(&predicate)).copied().unwrap_or(true))
    };
    fn visit(
        items: &mut Vec<Item>,
        path: &mut Vec<String>,
        holds: &impl Fn(&Item) -> bool,
        gone: &mut Vec<Vec<String>>,
    ) {
        items.retain_mut(|item| {
            let keep = holds(item);
            if let Item::Mod(module) = item {
                path.push(module.ident.to_string());
                if !keep {
                    gone.push(path.clone());
                } else if let Some((_, items)) = &mut module.content {
                    visit(items, path, holds, gone);
                }
                path.pop();
            }
            keep
        });
    }
    let mut gone = Vec::new();
    for file in files.iter_mut() {
        visit(
            &mut file.syntax.items,
            &mut file.module_path.clone(),
            &holds,
            &mut gone,
        );
    }
    files.retain(|file| !gone.iter().any(|path| file.module_path.starts_with(path)));
}
