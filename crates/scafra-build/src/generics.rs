//! Generic components are templates. Each concrete type that is injected
//! gives one component.
//!
//! Types are the text of the resolver, for example `crate::Cache<crate::User>`.
//! A parameter in a template is written as `$T`.

use std::collections::BTreeMap;

use crate::{
    model::{GraphNode, Mode},
    types::short_name,
};

/// More instances than this means that a template asks for a larger one of
/// itself.
const LIMIT: usize = 500;

#[derive(Debug, PartialEq, Eq)]
struct Term<'a> {
    name: &'a str,
    arguments: Vec<Term<'a>>,
}

/// Splits `dyn a::B<C, D<E>>` into a name and its arguments.
fn term(text: &str) -> Option<Term<'_>> {
    let text = text.trim();
    let Some(start) = text.find('<') else {
        return Some(Term {
            name: text,
            arguments: Vec::new(),
        });
    };
    let inner = text[start..].strip_prefix('<')?.strip_suffix('>')?;
    let mut depth = 0i32;
    let mut from = 0;
    let mut arguments = Vec::new();
    for (index, character) in inner.char_indices() {
        match character {
            '<' | '(' => depth += 1,
            '>' | ')' => depth -= 1,
            ',' if depth == 0 => {
                arguments.push(term(&inner[from..index])?);
                from = index + 1;
            }
            _ => {}
        }
    }
    arguments.push(term(&inner[from..])?);
    Some(Term {
        name: &text[..start],
        arguments,
    })
}

fn write(term: &Term<'_>) -> String {
    if term.arguments.is_empty() {
        return term.name.to_owned();
    }
    let arguments = term.arguments.iter().map(write).collect::<Vec<_>>();
    format!("{}<{}>", term.name, arguments.join(", "))
}

/// The value of each parameter that makes `pattern` equal to `concrete`.
pub(crate) fn unify(pattern: &str, concrete: &str) -> Option<BTreeMap<String, String>> {
    fn visit(
        pattern: &Term<'_>,
        concrete: &Term<'_>,
        found: &mut BTreeMap<String, String>,
    ) -> bool {
        if pattern.name.starts_with('$') && pattern.arguments.is_empty() {
            let value = write(concrete);
            return *found
                .entry(pattern.name.to_owned())
                .or_insert_with(|| value.clone())
                == value;
        }
        pattern.name == concrete.name
            && pattern.arguments.len() == concrete.arguments.len()
            && pattern
                .arguments
                .iter()
                .zip(&concrete.arguments)
                .all(|(pattern, concrete)| visit(pattern, concrete, found))
    }
    let mut found = BTreeMap::new();
    visit(&term(pattern)?, &term(concrete)?, &mut found).then_some(found)
}

/// Replaces `$T` everywhere in `text`.
pub(crate) fn substitute(text: &str, values: &BTreeMap<String, String>) -> String {
    let mut result = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('$') {
        result.push_str(&rest[..start]);
        let end = rest[start + 1..]
            .find(|character: char| !(character.is_alphanumeric() || character == '_'))
            .map_or(rest.len(), |end| start + 1 + end);
        let name = &rest[start..end];
        result.push_str(values.get(name).map_or(name, String::as_str));
        rest = &rest[end..];
    }
    result.push_str(rest);
    result
}

/// Writes the parameters of a declaration as `$T`.
pub(crate) fn mark(key: &str, parameters: &[String]) -> String {
    if parameters.is_empty() {
        return key.to_owned();
    }
    let mut result = String::with_capacity(key.len());
    let mut word = String::new();
    let mut after_path = false;
    let flush = |word: &mut String, result: &mut String, after_path: bool, next: char| {
        if !after_path && next != ':' && parameters.contains(word) {
            result.push('$');
        }
        result.push_str(word);
        word.clear();
    };
    for character in key.chars() {
        if character.is_alphanumeric() || character == '_' {
            word.push(character);
        } else {
            let was_word = !word.is_empty();
            flush(&mut word, &mut result, after_path, character);
            after_path = character == ':';
            if was_word && character != ':' {
                after_path = false;
            }
            result.push(character);
        }
    }
    flush(&mut word, &mut result, after_path, ' ');
    result
}

fn instantiate(template: &GraphNode, values: &BTreeMap<String, String>) -> GraphNode {
    let mut node = template.clone();
    node.template = false;
    let apply = |text: &mut String| *text = substitute(text, values);
    apply(&mut node.key);
    apply(&mut node.output_type);
    apply(&mut node.provider_expression);
    node.provides.iter_mut().for_each(apply);
    for dependency in &mut node.dependencies {
        dependency.key = substitute(&dependency.key, values);
    }
    for (owner, implemented) in &template.implementations {
        if let Some(values) = unify(owner, &node.key) {
            let implemented = substitute(implemented, &values);
            if !node.provides.contains(&implemented) {
                node.provides.push(implemented);
            }
        }
    }
    node.output = short_name(&node.key);
    let arguments = values
        .values()
        .map(|value| short_name(value))
        .collect::<Vec<_>>()
        .join(", ");
    node.provider = format!("{}<{arguments}>", template.provider);
    node
}

/// Adds a component for each concrete type of a template that is injected.
pub(crate) fn instantiate_templates(
    nodes: &mut Vec<GraphNode>,
    removed: &mut Vec<(String, String)>,
) -> Result<(), Vec<String>> {
    let (templates, concrete) = std::mem::take(nodes)
        .into_iter()
        .partition::<Vec<_>, _>(|node| node.template);
    *nodes = concrete;
    if templates.is_empty() {
        return Ok(());
    }
    let mut used = vec![0usize; templates.len()];
    let mut index = 0;
    while index < nodes.len() {
        for position in 0..nodes[index].dependencies.len() {
            let dependency = &nodes[index].dependencies[position];
            let key = dependency.key.clone();
            let qualifier = dependency.qualifier.clone();
            let any_qualifier = dependency.mode == Mode::Many && qualifier.is_none();
            let provided = |node: &GraphNode| {
                (any_qualifier || node.qualifier == qualifier)
                    && (node.key == key || node.provides.contains(&key))
            };
            if dependency.mode != Mode::Many
                && nodes
                    .iter()
                    .any(|node| provided(node) && !node.options.default)
            {
                continue;
            }
            for (template, used) in templates.iter().zip(&mut used) {
                if !(any_qualifier || template.qualifier == qualifier) {
                    continue;
                }
                let direct = std::iter::once(&template.key)
                    .chain(&template.provides)
                    .find_map(|pattern| unify(pattern, &key));
                // `impl<K> Store<K> for Cache<K>` names the parameters itself.
                let implemented = || {
                    template
                        .implementations
                        .iter()
                        .find_map(|(owner, implemented)| {
                            let owner = substitute(owner, &unify(implemented, &key)?);
                            unify(&template.key, &owner)
                        })
                };
                let values = direct.or_else(implemented);
                let Some(values) = values else { continue };
                let node = instantiate(template, &values);
                *used += 1;
                if node.key.contains('$')
                    || nodes
                        .iter()
                        .any(|other| other.key == node.key && other.qualifier == node.qualifier)
                {
                    continue;
                }
                nodes.push(node);
            }
            if nodes.len() > LIMIT + used.len() * 100 {
                return Err(vec![crate::with_code("SCF0110", format!(
                    "Scafra graph needs more than {LIMIT} types of a generic component; `{}` at {} asks for a larger type each time",
                    nodes[index].output, nodes[index].source
                ))]);
            }
        }
        index += 1;
    }
    for (template, used) in templates.iter().zip(used) {
        if used == 0 {
            removed.push((
                template.provider.clone(),
                "no component uses a concrete type of it".to_owned(),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pattern_finds_the_type_of_each_parameter() {
        let found = unify(
            "dyn crate::Repo<$T, $K>",
            "dyn crate::Repo<crate::User, Vec<u8>>",
        )
        .unwrap();
        assert_eq!(found["$T"], "crate::User");
        assert_eq!(found["$K"], "Vec<u8>");
        assert!(unify("crate::Pair<$T, $T>", "crate::Pair<u8, u16>").is_none());
        assert!(unify("crate::Cache<$T>", "crate::Other<u8>").is_none());
    }

    #[test]
    fn only_whole_unqualified_names_are_parameters() {
        let parameters = ["T".to_owned()];
        assert_eq!(
            mark("crate::T<T, crate::a::T, Tea, Vec<T>>", &parameters),
            "crate::T<$T, crate::a::T, Tea, Vec<$T>>"
        );
        let values = BTreeMap::from([("$T".to_owned(), "u8".to_owned())]);
        assert_eq!(substitute("a<$T, $Tea>", &values), "a<u8, $Tea>");
    }
}
