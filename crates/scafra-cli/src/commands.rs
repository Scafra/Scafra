use std::{
    io::{self, BufRead, IsTerminal, Write},
    path::{Path, PathBuf},
};

use anyhow::{bail, Context, Result};

use crate::{
    cli::{
        ApplicationKind, AsyncapiCommand, CommandKind, ConfigCommand, DbCommand, OpenapiCommand,
    },
    expand::expand,
    filesystem::{absolute_path, relative_path, run_cargo, run_dev},
    generator::create_project,
    project::{describe, run_program, Project},
};

/// Writes readable JSON to a file, or prints it for `-`.
fn write_json(path: &Path, value: &serde_json::Value) -> Result<()> {
    let text = format!("{}\n", serde_json::to_string_pretty(value)?);
    if path == Path::new("-") {
        print!("{text}");
        return Ok(());
    }
    std::fs::write(path, text).with_context(|| format!("could not write {}", path.display()))?;
    println!("Wrote {}", path.display());
    Ok(())
}

/// The editor reads `$schema` from the folder of the configuration file, so
/// the path starts there. Without a relative path, such as on another drive,
/// it is the path as given.
pub(crate) fn schema_reference(configuration: &Path, schema: &Path) -> String {
    let folder = configuration.parent().unwrap_or(Path::new(""));
    let relative =
        absolute_path(folder).and_then(|folder| relative_path(&folder, &absolute_path(schema)?));
    let Ok(relative) = relative else {
        return schema.display().to_string();
    };
    relative
        .components()
        .map(|component| component.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

fn read_json(path: &Path) -> Result<serde_json::Value> {
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("could not read {}", path.display()))?;
    serde_json::from_str(&text).with_context(|| format!("{} is not JSON", path.display()))
}

fn api_description(bin: Option<&str>) -> Result<serde_json::Value> {
    let description = describe(bin)?["openapi"].take();
    if description.is_null() {
        bail!("the application has no API description; run `scafra add openapi`");
    }
    Ok(description)
}

fn message_description(bin: Option<&str>) -> Result<serde_json::Value> {
    let document = describe(bin)?["documents"]["asyncapi"].take();
    if document.is_null() {
        bail!("the messages have no description; add the feature `asyncapi` to `scafra-messaging` in Cargo.toml");
    }
    if let Some(error) = document["error"].as_str() {
        bail!("{error}");
    }
    Ok(document)
}

fn compare(old: &serde_json::Value, new: &serde_json::Value, as_json: bool) -> Result<()> {
    for document in [old, new] {
        anyhow::ensure!(
            document["paths"].is_object(),
            "a file is not an OpenAPI document; `scafra openapi export` writes one"
        );
    }
    let changes = crate::contract::breaking(old, new);
    if as_json {
        println!("{}", serde_json::json!({"breaking": changes}));
    } else {
        for change in &changes {
            println!("{change}");
        }
    }
    if changes.is_empty() {
        if !as_json {
            println!("Nothing breaks the programs that use the API.");
        }
        return Ok(());
    }
    bail!(
        "{} change(s) break programs that use the API",
        changes.len()
    )
}

fn database(command: &DbCommand) -> Result<()> {
    match command {
        DbCommand::Import { tables, bin } => {
            crate::import::import(&Project::current()?, tables, bin.as_deref())
        }
        DbCommand::Migrate => run_program(&["scafra:migrate"]),
        DbCommand::Status { json: false } => run_program(&["scafra:status"]),
        DbCommand::Status { json: true } => run_program(&["scafra:status", "--json"]),
        DbCommand::Reset { force, seed } => {
            run_program(if *force {
                &["scafra:reset", "--force"]
            } else {
                &["scafra:reset"]
            })?;
            if *seed {
                run_program(&["scafra:seed"])?;
            }
            Ok(())
        }
        DbCommand::Seed { force: false } => run_program(&["scafra:seed"]),
        DbCommand::Seed { force: true } => run_program(&["scafra:seed", "--force"]),
    }
}

fn services(stop: bool, as_json: bool) -> Result<()> {
    let services = scafra_dev::services().map_err(anyhow::Error::msg)?;
    if stop {
        for service in &services {
            scafra_dev::stop(service).map_err(anyhow::Error::msg)?;
            println!("Stopped {}", service.container);
        }
    } else if as_json {
        let services = services
            .iter()
            .map(|service| {
                serde_json::json!({
                    "container": service.container,
                    "service": service.service,
                    "status": service.status,
                })
            })
            .collect::<Vec<_>>();
        println!("{}", serde_json::Value::from(services));
    } else {
        for service in &services {
            println!("{:36} {}", service.container, service.status);
        }
    }
    if services.is_empty() && !as_json {
        println!("Scafra has not started any containers.");
    }
    Ok(())
}

pub(crate) fn run(command: CommandKind) -> Result<()> {
    match command {
        CommandKind::New {
            name,
            kind,
            features,
            ci,
            frontend,
        } => {
            let kind = match (frontend, kind) {
                (Some(_), Some(kind)) if kind != ApplicationKind::Crud => {
                    bail!("`--frontend` belongs to `--kind crud`")
                }
                (Some(_), None) => Some(ApplicationKind::Crud),
                (_, kind) => kind,
            };
            let interactive = io::stdin().is_terminal() && io::stdout().is_terminal();
            let (name, kind) = complete(
                name,
                kind,
                interactive,
                &mut io::stdin().lock(),
                &mut io::stdout(),
            )?;
            create_project(&name, kind, &features, ci, frontend)
        }
        CommandKind::Dev {
            config_dir,
            config_file,
            poll_interval_ms,
            hot,
        } => {
            if hot {
                crate::hot::run(config_dir, config_file)
            } else {
                run_dev(config_dir, config_file, poll_interval_ms)
            }
        }
        CommandKind::Check => run_cargo("check"),
        CommandKind::Test {
            watch,
            poll_interval_ms,
            arguments,
        } => crate::watch::test(watch, poll_interval_ms.as_deref(), &arguments),
        CommandKind::Expand { bin, json } => expand(bin.as_deref(), json),
        CommandKind::Upgrade { dry_run } => crate::upgrade::upgrade(&Project::current()?, dry_run),
        CommandKind::Catalog { markdown } => {
            print!("{}", crate::add::catalog(markdown));
            Ok(())
        }
        CommandKind::Add { parts } => crate::add::add(&Project::current()?, &parts),
        CommandKind::Generate { what } => crate::generate::generate(&Project::current()?, &what),
        CommandKind::Explain {
            what,
            bin,
            json,
            fail_on_open,
            allow,
        } => {
            crate::explain::explain(&what, bin.as_deref(), json)?;
            if !fail_on_open {
                return Ok(());
            }
            anyhow::ensure!(
                what == "security",
                "`--fail-on-open` belongs to `scafra explain security`"
            );
            crate::explain::check_open(bin.as_deref(), &allow)
        }
        CommandKind::Config {
            what: ConfigCommand::Schema { output, bin },
        } => {
            let application = &describe(bin.as_deref())?["configSchema"];
            write_json(&output, &scafra_config::complete_schema(application))?;
            if output != Path::new("-") {
                let configuration = Project::current()
                    .map(|project| project.configuration())
                    .unwrap_or_else(|_| PathBuf::from("application.yaml"));
                println!(
                    "Put this at the top of {}:\n# yaml-language-server: $schema={}",
                    configuration
                        .strip_prefix(".")
                        .unwrap_or(&configuration)
                        .display(),
                    schema_reference(&configuration, &output)
                );
            }
            Ok(())
        }
        CommandKind::Openapi {
            what: OpenapiCommand::Export { output, bin },
        } => write_json(&output, &api_description(bin.as_deref())?),
        CommandKind::Asyncapi {
            what: AsyncapiCommand::Export { output, bin },
        } => write_json(&output, &message_description(bin.as_deref())?),
        CommandKind::Openapi {
            what:
                OpenapiCommand::Diff {
                    before,
                    after,
                    bin,
                    json,
                },
        } => {
            let old = read_json(&before)?;
            let new = match after {
                Some(after) => read_json(&after)?,
                None => api_description(bin.as_deref())?,
            };
            compare(&old, &new, json)
        }
        CommandKind::Openapi {
            what:
                OpenapiCommand::Client {
                    language,
                    from,
                    name,
                    output,
                    bin,
                },
        } => {
            let document = match from {
                Some(from) => crate::api::read(&from)?,
                None => api_description(bin.as_deref())?,
            };
            crate::api::client(&document, language, &name, output.as_deref())
        }
        CommandKind::Db { what } => database(&what),
        CommandKind::Services { stop, json } => services(stop, json),
        CommandKind::Package {
            tag,
            bin,
            binary,
            rust_image,
            write,
            arguments,
        } => crate::package::package(
            &Project::current()?,
            &crate::package::Options {
                tag,
                bin,
                binary,
                rust_image,
                write,
                arguments,
            },
        ),
        CommandKind::Kubernetes {
            image,
            output,
            replicas,
            namespace,
            force,
        } => crate::kubernetes::kubernetes(
            &Project::current()?,
            &crate::kubernetes::Options {
                image,
                output,
                replicas,
                namespace,
                force,
            },
        ),
        CommandKind::Doctor { json } => crate::doctor::doctor(json),
    }
}

/// Asks for the values that are not given as options. A script gets an error
/// or the default instead of a question.
pub(crate) fn complete(
    name: Option<PathBuf>,
    kind: Option<ApplicationKind>,
    interactive: bool,
    input: &mut impl BufRead,
    output: &mut impl Write,
) -> Result<(PathBuf, ApplicationKind)> {
    // With a name but no kind, the command has worked without questions
    // since the first version.
    let ask_kind = kind.is_none() && name.is_none();
    let name = match name {
        Some(name) => name,
        None if !interactive => {
            bail!("write a name, for example `scafra new my-app --kind crud`")
        }
        None => loop {
            let answer = ask("Name of the project: ", input, output)?;
            if !answer.is_empty() {
                break PathBuf::from(answer);
            }
        },
    };
    let kind = match kind {
        Some(kind) => kind,
        None if ask_kind => ask_for_kind(input, output)?,
        None => ApplicationKind::Web,
    };
    Ok((name, kind))
}

fn ask_for_kind(input: &mut impl BufRead, output: &mut impl Write) -> Result<ApplicationKind> {
    writeln!(output, "What do you want to build?")?;
    for (index, kind) in ApplicationKind::ALL.into_iter().enumerate() {
        writeln!(
            output,
            "  {}. {:9} {}",
            index + 1,
            kind.as_str(),
            kind.description()
        )?;
    }
    loop {
        let answer = ask("Number or name [1]: ", input, output)?;
        if answer.is_empty() {
            return Ok(ApplicationKind::Crud);
        }
        let chosen = ApplicationKind::ALL
            .into_iter()
            .enumerate()
            .find(|(index, kind)| (index + 1).to_string() == answer || kind.as_str() == answer);
        if let Some((_, kind)) = chosen {
            return Ok(kind);
        }
        writeln!(output, "`{answer}` is not on the list.")?;
    }
}

pub(crate) fn ask(
    question: &str,
    input: &mut impl BufRead,
    output: &mut impl Write,
) -> Result<String> {
    write!(output, "{question}")?;
    output.flush()?;
    let mut answer = String::new();
    if input
        .read_line(&mut answer)
        .context("could not read the answer")?
        == 0
    {
        bail!("no answer; nothing was created");
    }
    Ok(answer.trim().to_owned())
}
