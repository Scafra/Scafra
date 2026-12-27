//! Databases for development and tests. Not in release binaries.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use scafra_config::DatabaseConfig;
use scafra_data::{sqlx, Dialect, Driver};
use scafra_dev::Container;

use crate::{__private::GraphContext, launch::is_production};

fn postgres() -> Container {
    Container::new("postgres", "postgres:17-alpine", 5432)
        .environment("POSTGRES_USER", "scafra")
        .environment("POSTGRES_PASSWORD", "scafra")
        .arguments(["-c", "max_connections=500", "-c", "fsync=off"])
        // The image starts a server without a network first, to prepare itself.
        .ready_when(["pg_isready", "-h", "127.0.0.1", "-U", "scafra"])
}

fn mysql() -> Container {
    Container::new("mysql", "mysql:8.4", 3306)
        .environment("MYSQL_ROOT_PASSWORD", "scafra")
        .environment("MYSQL_DATABASE", "scafra")
        .arguments(["--max-connections=500"])
        .ready_when(["mysqladmin", "ping", "-h127.0.0.1", "-uroot", "-pscafra"])
}

/// The address of a server in a container.
async fn container(dialect: Dialect, project: String) -> Result<String, String> {
    let start = move || match dialect {
        Dialect::MySql => mysql()
            .start(&project)
            .map(|endpoint| format!("mysql://root:scafra@127.0.0.1:{}/scafra", endpoint.port())),
        _ => postgres().start(&project).map(|endpoint| {
            format!(
                "postgres://scafra:scafra@127.0.0.1:{}/scafra",
                endpoint.port()
            )
        }),
    };
    tokio::task::spawn_blocking(start)
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())
}

/// Finds a database when `data.url` is not set, and gives each test its own.
/// `name` is empty for the main database. `Ok(None)` leaves the configuration
/// as it is.
pub(crate) async fn find<D: Driver>(
    context: &GraphContext,
    name: &str,
    config: &DatabaseConfig,
) -> Result<Option<String>, String> {
    if context.is_test() {
        return test_database::<D>(context, config).await.map(Some);
    }
    if config.url.is_some() || is_production(context) || !context.dev_services() {
        return Ok(None);
    }
    let project = context.package_name().unwrap_or("app");
    if D::DIALECT == Dialect::Sqlite {
        let file = if name.is_empty() { project } else { name };
        tracing::info!("`data.url` is not set, so the database is `target/scafra/{file}.db`");
        std::fs::create_dir_all("target/scafra").map_err(|error| error.to_string())?;
        return Ok(Some(format!("sqlite://target/scafra/{file}.db")));
    }
    tracing::info!("`data.url` is not set, so a database is started in a container");
    let server = container(D::DIALECT, project.to_owned()).await?;
    if name.is_empty() {
        return Ok(Some(server));
    }
    let admin = connect::<D>(&server).await?;
    let database = name.replace(|character: char| !character.is_ascii_alphanumeric(), "_");
    // It is there already after the first start.
    let _ = execute::<D>(&admin, format!("create database {database}")).await;
    Ok(Some(with_database(&server, &database)))
}

async fn connect<D: Driver>(url: &str) -> Result<sqlx::Pool<D>, String> {
    let options = scafra_data::PoolOptions {
        max_connections: 1,
        acquire_timeout: std::time::Duration::from_secs(30),
        ..Default::default()
    };
    scafra_data::Db::<D>::connect(url, &options)
        .await
        .map(|database| database.pool().clone())
        .map_err(|error| {
            let cause = std::error::Error::source(&error)
                .map(ToString::to_string)
                .unwrap_or_default();
            format!("the server for tests does not answer: {error} {cause}")
        })
}

async fn execute<D: Driver>(pool: &sqlx::Pool<D>, sql: String) -> Result<(), sqlx::Error> {
    let mut connection = pool.acquire().await?;
    D::batch(&mut connection, scafra_data::__private::trusted(sql)).await
}

const PREFIX: &str = "scafra_test_";

/// A new and empty database that is deleted after the test.
async fn test_database<D: Driver>(
    context: &GraphContext,
    config: &DatabaseConfig,
) -> Result<String, String> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let name = format!(
        "{PREFIX}{now}_{}_{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    if D::DIALECT == Dialect::Sqlite {
        let path = std::env::temp_dir().join(format!("{name}.db"));
        let address = format!("sqlite://{}", path.display());
        context.at_test_end(Box::pin(async move {
            for end in ["", "-wal", "-shm", "-migrate"] {
                let mut path = path.clone().into_os_string();
                path.push(end);
                let _ = std::fs::remove_file(path);
            }
        }));
        return Ok(address);
    }
    let server = match std::env::var("SCAFRA_TEST_DATABASE_URL") {
        Ok(url) if url.starts_with(D::EXAMPLE.split(':').next().unwrap_or_default()) => url,
        _ => match &config.url {
            Some(url) => url.expose().to_owned(),
            None => container(D::DIALECT, "test".to_owned()).await?,
        },
    };
    let admin = connect::<D>(&server).await?;
    remove_old::<D>(&admin, now).await;
    execute::<D>(&admin, format!("create database {name}"))
        .await
        .map_err(|error| format!("a database for the test could not be made: {error}"))?;
    let address = with_database(&server, &name);
    context.at_test_end(Box::pin(async move {
        let _ = execute::<D>(&admin, drop_database(D::DIALECT, &name)).await;
        admin.close().await;
    }));
    Ok(address)
}

fn drop_database(dialect: Dialect, name: &str) -> String {
    match dialect {
        // Also when a connection of the test is still open.
        Dialect::Postgres => format!("drop database if exists {name} with (force)"),
        _ => format!("drop database if exists {name}"),
    }
}

/// A test that failed leaves its database. It goes an hour later.
async fn remove_old<D: Driver>(admin: &sqlx::Pool<D>, now: u64) {
    static DONE: AtomicU64 = AtomicU64::new(0);
    if DONE.fetch_add(1, Ordering::Relaxed) > 0 {
        return;
    }
    for name in D::database_names(admin).await.unwrap_or_default() {
        let made = name
            .strip_prefix(PREFIX)
            .and_then(|rest| rest.split('_').next())
            .and_then(|seconds| seconds.parse::<u64>().ok());
        if made.is_some_and(|made| made + 3600 < now) {
            let _ = execute::<D>(admin, drop_database(D::DIALECT, &name)).await;
        }
    }
}

/// The same server with another database.
fn with_database(url: &str, name: &str) -> String {
    let (address, parameters) = match url.split_once('?') {
        Some((address, parameters)) => (address, format!("?{parameters}")),
        None => (url, String::new()),
    };
    let start = address.find("://").map_or(0, |position| position + 3);
    let end = address[start..]
        .find('/')
        .map_or(address.len(), |position| start + position);
    format!("{}/{name}{parameters}", &address[..end])
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_name_of_the_database_is_replaced() {
        for (url, expected) in [
            ("postgres://a:b@h:1/shop", "postgres://a:b@h:1/x"),
            ("postgres://a@h", "postgres://a@h/x"),
            (
                "mysql://h/shop?ssl-mode=required",
                "mysql://h/x?ssl-mode=required",
            ),
        ] {
            assert_eq!(super::with_database(url, "x"), expected);
        }
    }
}
