//! `scafra explain`: why the application is put together as it is.

use std::collections::BTreeSet;

use anyhow::{bail, Result};
use serde_json::Value;

use crate::project::{ask, describe};

/// Every code with its cause and its solution.
pub(crate) const ERRORS: &str = include_str!("errors.md");

pub(crate) fn explain(what: &str, bin: Option<&str>, as_json: bool) -> Result<()> {
    if is_code(what) {
        let code = what.to_ascii_uppercase();
        let Some(text) = entry(&code) else {
            bail!("there is no error {code}");
        };
        if as_json {
            println!("{}", serde_json::json!({"code": code, "text": text}));
        } else {
            println!("{text}");
        }
        return Ok(());
    }
    if what == "startup" {
        let times = ask(bin, "scafra:startup", "startup")?["startup"].take();
        if as_json {
            println!("{times}");
        } else {
            println!("{}", startup(&times));
        }
        return Ok(());
    }
    let description = describe(bin)?;
    let text = match what {
        "graph" | "conditions" | "config" | "security" | "routes" | "modules" => {
            let part = match what {
                "graph" | "modules" => &description["graph"],
                "conditions" => &description["graph"]["components"],
                "config" => &description["configuration"],
                _ => &description["routes"],
            };
            if as_json {
                println!("{part}");
                return Ok(());
            }
            match what {
                "graph" => graph(part),
                "modules" => modules(part),
                "conditions" => conditions(part),
                "config" => config(part)?,
                _ => security(part),
            }
        }
        name => {
            let found = matching(&description["graph"]["components"], name, "output")
                .chain(matching(
                    &description["graph"]["components"],
                    name,
                    "provider",
                ))
                .fold(Vec::new(), |mut found, component| {
                    if !found.contains(&component) {
                        found.push(component);
                    }
                    found
                });
            if as_json {
                println!("{}", serde_json::json!(found));
                return Ok(());
            }
            component(&description["graph"], name, &found)?
        }
    };
    println!("{text}");
    Ok(())
}

pub(crate) fn is_code(text: &str) -> bool {
    text.get(..3)
        .is_some_and(|start| start.eq_ignore_ascii_case("scf"))
        && text.len() == 7
        && text[3..].bytes().all(|byte| byte.is_ascii_digit())
}

/// The part of the list from one heading to the next.
pub(crate) fn entry(code: &str) -> Option<&'static str> {
    let start = ERRORS.find(&format!("## {code} "))?;
    let text = &ERRORS[start + 3..];
    Some(text[..text.find("\n## ").unwrap_or(text.len())].trim_end())
}

fn list(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

/// `crate::orders::OrderService` as `OrderService`.
fn short(path: &str) -> String {
    let mut result = String::new();
    let mut word = String::new();
    for character in path.chars() {
        if character.is_alphanumeric() || character == '_' {
            word.push(character);
        } else if character == ':' {
            word.clear();
        } else {
            result.push_str(&std::mem::take(&mut word));
            result.push(character);
        }
    }
    result + &word
}

/// `crate::orders::OrderService::new` as `OrderService::new`.
fn provider(path: &str) -> String {
    match path.rsplit_once("::") {
        Some((start, "new")) => format!("{}::new", short(start)),
        _ => short(path),
    }
}

fn matching<'a>(
    components: &'a Value,
    name: &'a str,
    field: &'a str,
) -> impl Iterator<Item = &'a Value> {
    list(components).filter(move |component| {
        let given = short(text(&component[field]).trim_end_matches("::new"));
        let known = given.strip_prefix("dyn ").unwrap_or(&given);
        known == name || known.split(['<', ' ']).next() == Some(name)
    })
}

/// How long the parts of a start took, with the slowest first.
fn startup(times: &Value) -> String {
    let milliseconds = |value: &Value| value.as_f64().unwrap_or_default() / 1000.0;
    let mut lines = vec![
        format!(
            "{:>10.1} ms  configuration",
            milliseconds(&times["configuration"])
        ),
        format!(
            "{:>10.1} ms  components, of which",
            milliseconds(&times["components"])
        ),
    ];
    let mut quick = 0;
    for component in list(&times["providers"]) {
        let time = milliseconds(&component["microseconds"]);
        if time < 0.05 {
            quick += 1;
            continue;
        }
        lines.push(format!(
            "{time:>10.1} ms    {}",
            provider(text(&component["provider"]))
        ));
    }
    if quick > 0 {
        lines.push(format!("            {quick} more took no time"));
    }
    lines.push("Components that wait for something start together.".to_owned());
    lines.join("\n")
}

fn graph(graph: &Value) -> String {
    let mut lines = Vec::new();
    for component in list(&graph["components"]) {
        lines.push(format!(
            "{:40} {} at {}",
            short(text(&component["output"])),
            provider(text(&component["provider"])),
            text(&component["source"]),
        ));
        for dependency in list(&component["dependencies"]) {
            lines.push(format!(
                "    needs {:30} gets {}",
                short(text(&dependency["wanted"])),
                providers(dependency)
            ));
        }
    }
    for left_out in list(&graph["leftOut"]) {
        lines.push(format!(
            "{:40} is left out: {}",
            short(text(&left_out["provider"])),
            text(&left_out["reason"])
        ));
    }
    if lines.is_empty() {
        lines.push("The application has no components.".to_owned());
    }
    lines.push("\n`scafra explain <name>` tells why a component was chosen.".to_owned());
    lines.join("\n")
}

fn providers(dependency: &Value) -> String {
    let providers = list(&dependency["providers"])
        .map(|path| provider(text(path)))
        .collect::<Vec<_>>();
    if providers.is_empty() {
        "nothing".to_owned()
    } else {
        providers.join(", ")
    }
}

fn conditions(components: &Value) -> String {
    let lines = list(components)
        .filter(|component| component["condition"].is_object())
        .map(|component| {
            let condition = &component["condition"];
            let value = match condition["value"].as_str() {
                Some(value) => format!("it is `{value}`"),
                None => "it is not set".to_owned(),
            };
            format!(
                "{} {:40} when `{}`: {value}",
                if condition["met"] == true {
                    "used    "
                } else {
                    "not used"
                },
                provider(text(&component["provider"])),
                text(&condition["text"]),
            )
        })
        .collect::<Vec<_>>();
    if lines.is_empty() {
        "No component depends on the configuration.".to_owned()
    } else {
        lines.join("\n")
    }
}

/// Modules with `scafra::boundary!()`, and what they use of each other.
fn modules(graph: &Value) -> String {
    let mut lines = Vec::new();
    for module in list(&graph["modules"]) {
        lines.push(format!(
            "{:30} {}",
            text(&module["name"]),
            text(&module["source"])
        ));
        for used in list(&module["uses"]) {
            lines.push(format!(
                "    uses {:25} at {}",
                text(&used["name"]),
                text(&used["source"])
            ));
        }
    }
    if lines.is_empty() {
        lines.push("No module has `scafra::boundary!()`.".to_owned());
    }
    let cycle = list(&graph["moduleCycle"]).map(text).collect::<Vec<_>>();
    if !cycle.is_empty() {
        lines.push(format!("\nThey need each other: {}", cycle.join(" -> ")));
    }
    lines.join("\n")
}

fn config(values: &Value) -> Result<String> {
    if !values["error"].is_null() {
        let problems = list(&values["error"])
            .map(text)
            .collect::<Vec<_>>()
            .join("\n  ");
        bail!("the configuration is not valid:\n  {problems}");
    }
    Ok(list(values)
        .map(|value| {
            let shown = match &value["value"] {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            };
            format!(
                "{:45} {:30} {}",
                text(&value["key"]),
                shown,
                text(&value["source"])
            )
        })
        .collect::<Vec<_>>()
        .join("\n"))
}

/// Fails with the open routes that nobody has allowed, and with allowed ones
/// that are not open, so that the list stays true.
pub(crate) fn check_open(bin: Option<&str>, allowed: &[String]) -> Result<()> {
    let description = describe(bin)?;
    let problems = open_routes(&description["routes"], allowed);
    if problems.is_empty() {
        println!("Every route that is open to everyone is allowed to be.");
        return Ok(());
    }
    bail!("{}", problems.join("\n"))
}

fn open_routes(routes: &Value, allowed: &[String]) -> Vec<String> {
    let mut unused = allowed.iter().collect::<BTreeSet<_>>();
    let mut problems = Vec::new();
    for route in list(routes) {
        let access = text(&route["access"]);
        if !access.starts_with("public") {
            continue;
        }
        let (method, path) = (text(&route["method"]), text(&route["path"]));
        let name = format!("{method} {path}");
        let matching = allowed
            .iter()
            .filter(|allowed| **allowed == name || **allowed == path)
            .collect::<Vec<_>>();
        if matching.is_empty() {
            problems.push(format!(
                "`{name}` is {access}\n  help: protect it with `#[authenticated]`, `#[roles]` or `#[scopes]`, or add `--allow \"{name}\"`"
            ));
        }
        for allowed in matching {
            unused.remove(allowed);
        }
    }
    problems.extend(
        unused
            .iter()
            .map(|allowed| format!("`--allow \"{allowed}\"` fits no open route; remove it")),
    );
    problems
}

fn security(routes: &Value) -> String {
    list(routes)
        .map(|route| {
            format!(
                "{:7} {:40} {}",
                text(&route["method"]),
                text(&route["path"]),
                text(&route["access"])
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Answers "why was this provider chosen?".
fn component(graph: &Value, name: &str, found: &[&Value]) -> Result<String> {
    let mut lines = Vec::new();
    for component in found {
        lines.push(format!(
            "{}\n  provided by  {} at {}\n  kind         {}, one for each {}",
            short(text(&component["output"])),
            provider(text(&component["provider"])),
            text(&component["source"]),
            text(&component["kind"]),
            match text(&component["scope"]).to_ascii_lowercase().as_str() {
                "request" => "request",
                "transient" => "component that needs it",
                _ => "application",
            },
        ));
        if component["default"] == true {
            lines.push("  default      used because nothing else provides the type".to_owned());
        }
        let condition = &component["condition"];
        if condition.is_object() {
            lines.push(format!(
                "  condition    `{}` is {}",
                text(&condition["text"]),
                if condition["met"] == true {
                    "met, so it is used"
                } else {
                    "not met, so it is not used"
                }
            ));
        }
        for dependency in list(&component["dependencies"]) {
            lines.push(format!(
                "  needs        {} and gets {}: {}",
                short(text(&dependency["wanted"])),
                providers(dependency),
                text(&dependency["reason"])
            ));
        }
        for user in list(&graph["components"]) {
            for dependency in list(&user["dependencies"]).filter(|dependency| {
                list(&dependency["providers"]).any(|provider| {
                    *provider == component["provider"] || *provider == component["output"]
                })
            }) {
                lines.push(format!(
                    "  used by      {} at {}: {}",
                    short(text(&user["output"])),
                    text(&user["source"]),
                    text(&dependency["reason"])
                ));
            }
        }
    }
    for left_out in
        list(&graph["leftOut"]).filter(|left_out| short(text(&left_out["provider"])).contains(name))
    {
        lines.push(format!(
            "{}\n  is left out  {}",
            short(text(&left_out["provider"])),
            text(&left_out["reason"])
        ));
    }
    if lines.is_empty() {
        // A trait, or a type that is injected in another form.
        let mut seen = BTreeSet::new();
        for user in list(&graph["components"]) {
            for dependency in list(&user["dependencies"]) {
                let wanted = short(text(&dependency["wanted"]));
                let mut words =
                    wanted.split(|letter: char| !(letter.is_alphanumeric() || letter == '_'));
                if words.any(|word| word == name) && seen.insert(wanted.clone()) {
                    lines.push(format!(
                        "{wanted}\n  provided by  {}: {}",
                        providers(dependency),
                        text(&dependency["reason"])
                    ));
                }
            }
        }
    }
    if lines.is_empty() {
        let known = list(&graph["components"])
            .map(|component| short(text(&component["output"])))
            .filter(|name| !name.starts_with("fn ") && !name.ends_with("()"))
            .collect::<Vec<_>>();
        bail!(
            "no component is called `{name}`; the application has {}",
            known.join(", ")
        );
    }
    Ok(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::Path};

    #[test]
    fn open_routes_are_problems_unless_they_are_allowed() {
        let routes = serde_json::json!([
            {"method": "GET", "path": "/", "access": "public, because the route says so"},
            {"method": "POST", "path": "/login", "access": "public, because the route says so"},
            {"method": "GET", "path": "/orders", "access": "a signed-in user"},
        ]);
        let problems = |allowed: &[&str]| {
            let allowed = allowed
                .iter()
                .map(|text| (*text).to_owned())
                .collect::<Vec<_>>();
            open_routes(&routes, &allowed)
        };
        assert_eq!(problems(&["GET /", "/login"]), Vec::<String>::new());
        assert!(problems(&["/login"])[0].starts_with("`GET /` is public"));
        assert!(problems(&["/", "/login", "/orders"])[0].contains("remove it"));
    }

    #[test]
    fn paths_are_shortened_inside_types() {
        assert_eq!(
            short("::std::sync::Arc<dyn crate::orders::Orders>"),
            "Arc<dyn Orders>"
        );
    }

    #[test]
    fn a_code_shows_its_own_text_only() {
        let text = entry("SCF0101").unwrap();
        assert!(text.starts_with("SCF0101 "));
        assert!(!text.contains("## SCF0102"));
        assert!(is_code("scf0101") && !is_code("SCFClock"));
    }

    /// Collects `SCF` and four digits from the sources of Scafra.
    fn codes_in(directory: &Path, found: &mut BTreeSet<String>) {
        for entry in fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                codes_in(&path, found);
            } else if path.extension().is_some_and(|extension| extension == "rs")
                && !path.ends_with("explain.rs")
            {
                let text = fs::read_to_string(&path).unwrap();
                for (position, _) in text
                    .match_indices("\"SCF0")
                    .chain(text.match_indices(" SCF0"))
                {
                    if let Some(code) = text.get(position + 1..position + 8) {
                        if is_code(code) {
                            found.insert(code.to_owned());
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn every_code_is_explained_and_every_explanation_is_used() {
        let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut used = BTreeSet::new();
        for entry in fs::read_dir(crates).unwrap() {
            let source = entry.unwrap().path().join("src");
            if source.is_dir() {
                codes_in(&source, &mut used);
            }
        }
        let explained = ERRORS
            .lines()
            .filter_map(|line| line.strip_prefix("## ")?.split(' ').next())
            .map(str::to_owned)
            .collect::<BTreeSet<_>>();
        assert_eq!(used, explained);
    }
}
