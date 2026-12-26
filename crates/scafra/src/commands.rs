//! What a program can do with its database without starting.

use std::process::exit;

use serde_json::json;

use crate::{
    context::{GraphContext, MigrationFiles},
    data::{default_pool, DataError, Migrations},
    launch::{arguments, asks_for_migrations, is_production},
};

/// Ends the process when the command line names one of these.
pub(crate) async fn run(context: &GraphContext, files: MigrationFiles) {
    let command = arguments().get(1).map(String::as_str);
    let has = |flag: &str| arguments().iter().any(|argument| argument == flag);
    let migrations = Migrations::new(files);
    let result = match command {
        _ if asks_for_migrations() => migrate(context, &migrations).await,
        Some("scafra:status") => status(context, &migrations, has("--json")).await,
        Some("scafra:tables") => tables(context).await,
        Some("scafra:reset") => reset(context, &migrations, has("--force")).await,
        _ => return,
    };
    match result {
        Ok(message) => {
            println!("{message}");
            if asks_for_migrations() {
                // Only the providers know the migrations of further databases,
                // and the tables of libraries.
                return;
            }
            exit(0);
        }
        Err(error) => {
            eprintln!("{error}");
            exit(1);
        }
    }
}

fn explain(error: &DataError) -> String {
    let cause = std::error::Error::source(error)
        .map(|cause| format!(": {cause}"))
        .unwrap_or_default();
    format!(
        "The database was not changed: {error}{cause}\n`scafra explain {}` tells more",
        error.code()
    )
}

async fn pool(context: &GraphContext) -> Result<crate::data::DefaultPool, String> {
    if let Ok(config) = context.config() {
        // The answer of the command goes to the standard output.
        scafra_foundation::init_tool_logging(&config.logging);
    }
    default_pool(context).await.map_err(|error| explain(&error))
}

async fn migrate(context: &GraphContext, migrations: &Migrations) -> Result<String, String> {
    let pool = pool(context).await?;
    let status = migrations.status(&pool).await.unwrap_or_default();
    migrations
        .run(&pool)
        .await
        .map_err(|error| explain(&error))?;
    Ok(format!(
        "The database is up to date. {} migration(s) ran.",
        status.pending.len()
    ))
}

/// Only reads, also when there are migrations that did not run.
async fn tables(context: &GraphContext) -> Result<String, String> {
    let pool = pool(context).await?;
    let columns = crate::data::describe_tables(&pool)
        .await
        .map_err(|error| explain(&error))?;
    let dialect = <crate::data::DefaultDriver as crate::data::Driver>::DIALECT;
    Ok(json!({ "dialect": format!("{dialect:?}"), "columns": columns }).to_string())
}

async fn status(
    context: &GraphContext,
    migrations: &Migrations,
    as_json: bool,
) -> Result<String, String> {
    let pool = pool(context).await?;
    let status = migrations
        .status(&pool)
        .await
        .map_err(|error| explain(&error))?;
    if as_json {
        return Ok(describe_status(migrations, &status).to_string());
    }
    let lines = states(migrations, &status)
        .map(|(version, description, state)| format!("{version:>6}  {description:40}  {state}"))
        .collect::<Vec<_>>();
    Ok(if lines.is_empty() {
        "The application has no migrations.".to_owned()
    } else {
        lines.join("\n")
    })
}

fn states<'a>(
    migrations: &'a Migrations,
    status: &'a crate::data::MigrationStatus,
) -> impl Iterator<Item = (i64, &'a str, &'static str)> {
    migrations.files().map(|(version, description)| {
        let state = if status.pending.contains(&version) {
            "pending"
        } else if status.changed.contains(&version) {
            "changed after it ran"
        } else {
            "applied"
        };
        (version, description, state)
    })
}

pub(crate) fn describe_status(
    migrations: &Migrations,
    status: &crate::data::MigrationStatus,
) -> serde_json::Value {
    states(migrations, status)
        .map(|(version, description, state)| {
            json!({"version": version, "description": description, "state": state})
        })
        .collect()
}

/// Removes everything and runs the migrations again. Never for production, and
/// only with `--force` for a database on another machine.
async fn reset(
    context: &GraphContext,
    migrations: &Migrations,
    force: bool,
) -> Result<String, String> {
    if is_production(context) {
        return Err("The profile is for production. Scafra never resets its database.".to_owned());
    }
    let is_local = context
        .config()
        .ok()
        // Without an address it is the database that Scafra started here.
        .is_some_and(|config| {
            config
                .data
                .url
                .as_ref()
                .is_none_or(|url| is_local(url.expose()))
        });
    if !is_local && !force {
        return Err(
            "The database is on another machine. Add `--force` if it may be deleted.".to_owned(),
        );
    }
    let pool = pool(context).await?;
    migrations
        .reset(&pool)
        .await
        .map_err(|error| explain(&error))?;
    Ok("The database was deleted and made again.".to_owned())
}

/// A file, or a server on this machine.
fn is_local(url: &str) -> bool {
    if url.starts_with("sqlite:") {
        return true;
    }
    let Some((_, rest)) = url.split_once("://") else {
        return false;
    };
    // A parameter can name another host than the address does.
    let (address, parameters) = rest.split_once('?').unwrap_or((rest, ""));
    let authority = address.split('/').next().unwrap_or_default();
    let host = authority.rsplit('@').next().unwrap_or_default();
    let host = match host.strip_prefix('[') {
        Some(rest) => rest.split(']').next().unwrap_or_default(),
        None => host.split(':').next().unwrap_or_default(),
    };
    matches!(host, "localhost" | "127.0.0.1" | "::1")
        && !parameters
            .split('&')
            .any(|parameter| parameter.starts_with("host"))
}

#[cfg(test)]
mod tests {
    use super::is_local;

    #[test]
    fn only_databases_on_this_machine_are_local() {
        for url in [
            "postgres://a:b@localhost:5432/shop",
            "postgres://localhost/shop",
            "mysql://a:p%40ss@127.0.0.1/shop",
            "postgres://a@[::1]:5432/shop",
            "sqlite://shop.db",
        ] {
            assert!(is_local(url), "{url}");
        }
        for url in [
            "postgres://a:b@db.example.com/shop",
            "postgres://localhost:x@db.example.com/shop",
            "postgres://localhost.example.com/shop",
            "postgres://localhost/shop?host=db.example.com",
            "localhost",
        ] {
            assert!(!is_local(url), "{url}");
        }
    }
}
