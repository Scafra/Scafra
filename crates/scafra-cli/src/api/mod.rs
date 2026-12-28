//! Code from an OpenAPI document: routes for a system that takes over from
//! another one, and clients in Rust and TypeScript.

mod model;
mod rust;
mod typescript;

use std::{fs, path::Path};

use anyhow::{bail, Context, Result};
use clap::ValueEnum;
use serde_json::Value;

use crate::{generate, project::Project};
use model::Api;

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
pub(crate) enum Language {
    #[value(alias = "ts")]
    Typescript,
    Rust,
}

/// Reads JSON or YAML.
pub(crate) fn read(path: &Path) -> Result<Value> {
    let text =
        fs::read_to_string(path).with_context(|| format!("could not read {}", path.display()))?;
    let document: Value = if text.trim_start().starts_with('{') {
        serde_json::from_str(&text).with_context(|| format!("{} is not JSON", path.display()))?
    } else {
        serde_yaml::from_str(&text).with_context(|| format!("{} is not YAML", path.display()))?
    };
    if document["swagger"].is_string() {
        bail!("the document is Swagger 2; convert it to OpenAPI 3 first, for example with https://converter.swagger.io");
    }
    if !document["paths"].is_object() {
        bail!("{} is not an OpenAPI document", path.display());
    }
    Ok(document)
}

/// `scafra generate from-openapi`
pub(crate) fn routes(project: &mut Project, path: &Path, name: &str) -> Result<()> {
    if !project.has_web() {
        bail!("the application has no web server; add the feature `web`");
    }
    let api = Api::read(&read(path)?);
    let text = rust::routes(&api, generate::has_openapi(project));
    prepare(project, &api)?;
    generate::write(project, name, &text)?;
    project.save_manifest()?;
    println!(
        "{} routes answer 501 until you write them.",
        api.operations.len()
    );
    report(&api);
    Ok(())
}

/// `scafra openapi client`
pub(crate) fn client(
    document: &Value,
    language: Language,
    name: &str,
    output: Option<&Path>,
) -> Result<()> {
    let api = Api::read(document);
    let name = &generate::snake(name);
    match (language, output) {
        (Language::Typescript, output) => {
            let output = output.unwrap_or(Path::new("api.ts"));
            fs::write(output, typescript::client(&api))
                .with_context(|| format!("could not write {}", output.display()))?;
            println!("Wrote {}", output.display());
        }
        (Language::Rust, Some(output)) => {
            fs::write(output, rust::client(&api, name))
                .with_context(|| format!("could not write {}", output.display()))?;
            generate::format(output);
            println!("Wrote {}", output.display());
        }
        (Language::Rust, None) => {
            let mut project = Project::current()?;
            project.check_workspace()?;
            prepare(&mut project, &api)?;
            project.add_library("scafra-client")?;
            generate::write(&project, name, &rust::client(&api, name))?;
            project.save_manifest()?;
            println!("Say where it is: clients.{name}.url in application.yaml");
        }
    }
    report(&api);
    Ok(())
}

fn prepare(project: &mut Project, api: &Api) -> Result<()> {
    for feature in rust::features(api) {
        project.add_feature(feature)?;
        let version = if feature == "uuid" { "1" } else { "0.4" };
        project.add_dependency(feature, version, &["serde"]);
    }
    project.add_dependency("serde", "1", &["derive"]);
    if api.shapes().any(|shape| *shape == model::Shape::Any) {
        project.add_dependency("serde_json", "1", &[]);
    }
    Ok(())
}

fn report(api: &Api) {
    if !api.left_out.is_empty() {
        println!("\nNot carried over:");
        for reason in &api.left_out {
            println!("- {reason}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn api() -> Api {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/files/old-system.yaml");
        Api::read(&read(&path).unwrap())
    }

    #[test]
    fn a_document_becomes_types_and_operations() {
        let api = api();
        let names: Vec<_> = api.operations.iter().map(|one| &*one.name).collect();
        assert_eq!(
            names,
            [
                "sign_in",
                "list_orders",
                "list_orders_post",
                "get_orders_order_id_lines_type",
                "delete_orders_order_id_lines_type",
                "get_report",
                "put_report"
            ]
        );
        assert_eq!(
            api.left_out,
            ["GET /files/{name}.pdf: a part of the path is more than one value"]
        );
        assert!(api.find("Unused").is_none());

        let routes = rust::routes(&api, true);
        for expected in [
            "#[post(\"/orders\")]",
            "Valid(_body): Valid<Json<NewOrder>>) -> Result<Created<Order>>",
            "Path((_order_id, _type)): Path<(Uuid, String)>",
            "#[serde(rename = \"in progress\")]\n    InProgress,",
            "#[validate(length(min = 1, max = 50), nested)]",
            "pub crate_: String",
            "replaces: Option<Box<Order>>",
            "#[public]\nasync fn delete_orders",
        ] {
            assert!(routes.contains(expected), "{expected}\n{routes}");
        }
    }
}
