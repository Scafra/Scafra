use std::path::Path;

use anyhow::Result;

use crate::{
    cli::{ApplicationKind, Capability},
    filesystem::local_dependency,
};

/// Without line numbers for the dependencies the first build is a sixth
/// shorter. A stack trace still names their functions.
const PROFILES: &str = r#"[profile.dev]
debug = "line-tables-only"

[profile.dev.package."*"]
debug = false

[profile.release]
lto = "fat"
codegen-units = 1
"#;

pub(crate) const STANDARD_DIRECTORIES: &[&str] = &[
    "src",
    "src/main",
    "src/main/controllers",
    "src/main/services",
    "src/main/repositories",
    "src/main/beans",
    "src/main/config",
    "src/main/models",
    "src/main/errors",
    "src/resources",
    "tests",
];

pub(crate) fn template_files(
    project: &Path,
    package_name: &str,
    kind: ApplicationKind,
    features: &[Capability],
) -> Result<Vec<(&'static str, String)>> {
    if kind == ApplicationKind::Crud {
        return crud_files(project, package_name, features);
    }
    if kind == ApplicationKind::Extension {
        return extension_files(project, package_name);
    }
    if kind == ApplicationKind::Fullstack {
        return fullstack_files(project, package_name, features);
    }
    if matches!(kind, ApplicationKind::Worker | ApplicationKind::Cli) {
        return program_files(project, package_name, kind, features);
    }
    let mut selected = std::collections::BTreeSet::from(["mimalloc", "web"]);
    selected.extend(features.iter().map(|feature| feature.as_str()));
    let selected = selected
        .into_iter()
        .map(|feature| format!("\"{feature}\""))
        .collect::<Vec<_>>()
        .join(", ");
    let source = match local_dependency(project, "scafra")? {
        Some(dependency) => dependency.trim_end_matches(" }").to_owned(),
        None => format!("scafra = {{ version = \"{}\"", env!("CARGO_PKG_VERSION")),
    };
    let scafra_dependency =
        format!("{source}, default-features = false, features = [{selected}] }}");
    let mut configuration = "server:\n  host: 127.0.0.1\n  port: 8080\n  timeout: 30\n  max_request_body_bytes: 1048576\n  header_read_timeout_seconds: 10\n  idle_timeout_seconds: 60\n  max_connections: 10000\n  max_header_bytes: 32768\n  http1_keep_alive: true\nshutdown:\n  grace_period_seconds: 30\n  force_after_grace: true\nlogging:\n  level: info\n  backtrace: off\n".to_owned();
    let remote_jwt = features
        .iter()
        .any(|feature| matches!(feature, Capability::Jwks | Capability::Standard));
    let jwt = remote_jwt || features.contains(&Capability::Jwt);
    let security = jwt || features.contains(&Capability::Security);
    if security {
        configuration.push_str("security:\n  enabled: true\n");
        if jwt {
            configuration.push_str("  jwt:\n    enabled: true\n");
        }
    }
    let serde_dependency = if kind.needs_serde() {
        "serde = { version = \"1\", features = [\"derive\"] }\n"
    } else {
        ""
    };
    let cargo_toml = format!(
        "[package]\nname = \"{package_name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n\n[dependencies]\n{scafra_dependency}\n{serde_dependency}\n[build-dependencies]\n{}\n\n{PROFILES}",
        dependency(project, "scafra-build", &[])?,
    );

    let mut files = vec![
        ("Cargo.toml", cargo_toml),
        (
            "build.rs",
            include_str!("../templates/crud/build.rs.txt").to_owned(),
        ),
        ("src/resources/application.yaml", configuration),
        (
            "src/main.rs",
            "#[scafra::main]\nasync fn main() {}\n".to_owned(),
        ),
        ("README.md", project_readme(kind)),
        (".gitignore", "/target\n".to_owned()),
    ];

    let has_openapi = features
        .iter()
        .any(|feature| matches!(feature, Capability::Openapi | Capability::StarterApi));
    match kind {
        ApplicationKind::Web => add_web_files(&mut files),
        ApplicationKind::Api => add_api_files(&mut files, has_openapi),
        ApplicationKind::Service => add_service_files(&mut files),
        ApplicationKind::Monolith => add_monolith_files(&mut files, has_openapi),
        // Written above.
        ApplicationKind::Crud
        | ApplicationKind::Fullstack
        | ApplicationKind::Worker
        | ApplicationKind::Cli
        | ApplicationKind::Extension => {}
    }

    Ok(files)
}

/// `scafra = { path = "..." }` in a checkout and a version otherwise.
fn dependency(project: &Path, name: &str, features: &[&str]) -> Result<String> {
    let source = match local_dependency(project, name)? {
        Some(dependency) => dependency.trim_end_matches(" }").to_owned(),
        None => format!("{name} = {{ version = \"{}\"", env!("CARGO_PKG_VERSION")),
    };
    if features.is_empty() {
        return Ok(format!("{source} }}"));
    }
    let features = features
        .iter()
        .map(|feature| format!("\"{feature}\""))
        .collect::<Vec<_>>()
        .join(", ");
    Ok(format!("{source}, features = [{features}] }}"))
}

fn crud_files(
    project: &Path,
    package_name: &str,
    features: &[Capability],
) -> Result<Vec<(&'static str, String)>> {
    let mut selected = std::collections::BTreeSet::from(["mimalloc", "starter-api"]);
    selected.extend(features.iter().map(|feature| feature.as_str()));
    let selected = selected.into_iter().collect::<Vec<_>>();
    let manifest = format!(
        "[package]\nname = \"{package_name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n\n[dependencies]\n{}\nserde = {{ version = \"1\", features = [\"derive\"] }}\n\n[dev-dependencies]\n{}\n\n[build-dependencies]\n{}\n\n{PROFILES}",
        dependency(project, "scafra", &selected)?,
        dependency(project, "scafra", &["test"])?,
        dependency(project, "scafra-build", &[])?,
    );
    let text = |text: &str| text.to_owned();
    Ok(vec![
        ("Cargo.toml", manifest),
        (
            "build.rs",
            text(include_str!("../templates/crud/build.rs.txt")),
        ),
        (
            "src/main.rs",
            text(include_str!("../templates/crud/main.rs.txt")),
        ),
        (
            "src/tasks.rs",
            text(include_str!("../templates/crud/tasks.rs.txt")),
        ),
        (
            "src/tests.rs",
            text(include_str!("../templates/crud/tests.rs.txt")),
        ),
        (
            "migrations/0001_create_tasks.sql",
            text(include_str!("../templates/crud/migration.sql")),
        ),
        (
            "application.yaml",
            text(include_str!("../templates/crud/application.yaml")),
        ),
        (
            "application-dev.yaml",
            text(include_str!("../templates/crud/application-dev.yaml")),
        ),
        (
            "application-test.yaml",
            text(include_str!("../templates/crud/application-test.yaml")),
        ),
        (
            "application-production.yaml",
            text(include_str!(
                "../templates/crud/application-production.yaml"
            )),
        ),
        (".gitignore", text("/target\n")),
        (
            "README.md",
            include_str!("../templates/crud/README.md").replace("{{NAME}}", package_name),
        ),
    ])
}

/// Where each file goes. `__NAME__` is the name of the application.
const FULLSTACK: &[(&str, &str)] = &[
    (
        "migrations/0001_create_accounts.sql",
        include_str!("../templates/fullstack/migrations/accounts.sql"),
    ),
    (
        "migrations/0002_create_notes.sql",
        include_str!("../templates/fullstack/migrations/notes.sql"),
    ),
    (
        "src/accounts.rs",
        include_str!("../templates/fullstack/src/accounts.rs.txt"),
    ),
    (
        "src/letters.rs",
        include_str!("../templates/fullstack/src/letters.rs.txt"),
    ),
    (
        "src/main.rs",
        include_str!("../templates/fullstack/src/main.rs.txt"),
    ),
    (
        "src/notes.rs",
        include_str!("../templates/fullstack/src/notes.rs.txt"),
    ),
    (
        "src/pages.rs",
        include_str!("../templates/fullstack/src/pages.rs.txt"),
    ),
    (
        "src/settings.rs",
        include_str!("../templates/fullstack/src/settings.rs.txt"),
    ),
    (
        "src/sign_in.rs",
        include_str!("../templates/fullstack/src/sign_in.rs.txt"),
    ),
    (
        "src/tests.rs",
        include_str!("../templates/fullstack/src/tests.rs.txt"),
    ),
    (
        "templates/account.html",
        include_str!("../templates/fullstack/templates/account.html"),
    ),
    (
        "templates/base.html",
        include_str!("../templates/fullstack/templates/base.html"),
    ),
    (
        "templates/code.html",
        include_str!("../templates/fullstack/templates/code.html"),
    ),
    (
        "templates/confirm.html",
        include_str!("../templates/fullstack/templates/confirm.html"),
    ),
    (
        "templates/error.html",
        include_str!("../templates/fullstack/templates/error.html"),
    ),
    (
        "templates/forgot.html",
        include_str!("../templates/fullstack/templates/forgot.html"),
    ),
    (
        "templates/login.html",
        include_str!("../templates/fullstack/templates/login.html"),
    ),
    (
        "templates/mail.html",
        include_str!("../templates/fullstack/templates/mail.html"),
    ),
    (
        "templates/message.html",
        include_str!("../templates/fullstack/templates/message.html"),
    ),
    (
        "templates/notes.html",
        include_str!("../templates/fullstack/templates/notes.html"),
    ),
    (
        "templates/recovery_codes.html",
        include_str!("../templates/fullstack/templates/recovery_codes.html"),
    ),
    (
        "templates/register.html",
        include_str!("../templates/fullstack/templates/register.html"),
    ),
    (
        "templates/remove_second_factor.html",
        include_str!("../templates/fullstack/templates/remove_second_factor.html"),
    ),
    (
        "templates/reset.html",
        include_str!("../templates/fullstack/templates/reset.html"),
    ),
    (
        "templates/second_factor.html",
        include_str!("../templates/fullstack/templates/second_factor.html"),
    ),
    (
        "templates/signed_in.html",
        include_str!("../templates/fullstack/templates/signed_in.html"),
    ),
    (
        "static/app.css",
        include_str!("../templates/fullstack/static/app.css"),
    ),
    (
        "application.yaml",
        include_str!("../templates/fullstack/application.yaml"),
    ),
    (
        "application-dev.yaml",
        include_str!("../templates/fullstack/application-dev.yaml"),
    ),
    (
        "application-test.yaml",
        include_str!("../templates/fullstack/application-test.yaml"),
    ),
    (
        "application-production.yaml",
        include_str!("../templates/fullstack/application-production.yaml"),
    ),
    (
        "README.md",
        include_str!("../templates/fullstack/README.md"),
    ),
];

/// Shared with `scafra add views`.
pub(crate) const HTMX: &str = include_str!("../templates/htmx.min.js");
pub(crate) const HTMX_LICENSE: &str = include_str!("../templates/htmx.LICENSE");

fn fullstack_files(
    project: &Path,
    package_name: &str,
    features: &[Capability],
) -> Result<Vec<(&'static str, String)>> {
    let mut selected = std::collections::BTreeSet::from([
        "accounts", "actuator", "devui", "jobs", "mimalloc", "security", "sqlite", "web",
    ]);
    selected.extend(features.iter().map(|feature| feature.as_str()));
    let selected = selected.into_iter().collect::<Vec<_>>();
    let manifest = format!(
        "[package]\nname = \"{package_name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n\n[dependencies]\naskama = \"0.16\"\n{}\n{}\n{}\n{}\nserde = {{ version = \"1\", features = [\"derive\"] }}\n\n[dev-dependencies]\n{}\n\n[build-dependencies]\n{}\n\n{PROFILES}",
        dependency(project, "scafra", &selected)?,
        dependency(project, "scafra-mail", &[])?,
        dependency(project, "scafra-session", &["database"])?,
        dependency(project, "scafra-views", &[])?,
        dependency(project, "scafra", &["test"])?,
        dependency(project, "scafra-build", &[])?,
    );
    let mut files = vec![
        ("Cargo.toml", manifest),
        (
            "build.rs",
            include_str!("../templates/crud/build.rs.txt").to_owned(),
        ),
        (".gitignore", "/target\n*.db\n*.db-*\n".to_owned()),
        ("static/htmx.min.js", HTMX.to_owned()),
        ("static/htmx.LICENSE", HTMX_LICENSE.to_owned()),
    ];
    for (path, text) in FULLSTACK {
        files.push((path, text.replace("__NAME__", package_name)));
    }
    Ok(files)
}

/// A library, and a small application that uses it.
fn extension_files(project: &Path, package_name: &str) -> Result<Vec<(&'static str, String)>> {
    let library = package_name.replace('-', "_");
    let write = |text: &str| {
        text.replace("__NAME__", package_name)
            .replace("__LIBRARY__", &library)
    };
    let manifest = write(include_str!("../templates/extension/Cargo.toml.txt"))
        .replace("__SCAFRA__", &dependency(project, "scafra", &[])?);
    Ok(vec![
        ("Cargo.toml", manifest),
        (
            "src/lib.rs",
            write(include_str!("../templates/extension/lib.rs.txt")),
        ),
        (
            "example/Cargo.toml",
            write(include_str!("../templates/extension/example.toml.txt")),
        ),
        (
            "example/src/main.rs",
            write(include_str!("../templates/extension/example.rs.txt")),
        ),
        (
            "example/application.yaml",
            write(include_str!("../templates/extension/application.yaml")),
        ),
        (".gitignore", "/target\n".to_owned()),
        (
            "README.md",
            write(include_str!("../templates/extension/README.md")),
        ),
    ])
}

/// Programs without a web server.
fn program_files(
    project: &Path,
    package_name: &str,
    kind: ApplicationKind,
    features: &[Capability],
) -> Result<Vec<(&'static str, String)>> {
    let mut selected = std::collections::BTreeSet::from(["worker"]);
    if kind == ApplicationKind::Worker {
        selected.insert("mimalloc");
    }
    selected.extend(features.iter().map(|feature| feature.as_str()));
    let selected = selected.into_iter().collect::<Vec<_>>();
    let (main, readme, configuration, dependencies) = if kind == ApplicationKind::Cli {
        (
            include_str!("../templates/cli/main.rs.txt"),
            include_str!("../templates/cli/README.md"),
            include_str!("../templates/cli/application.yaml"),
            "clap = { version = \"4\", features = [\"derive\"] }\nserde = { version = \"1\", features = [\"derive\"] }\n",
        )
    } else {
        (
            include_str!("../templates/worker/main.rs.txt"),
            include_str!("../templates/worker/README.md"),
            include_str!("../templates/worker/application.yaml"),
            "serde = { version = \"1\", features = [\"derive\"] }\ntokio = { version = \"1\", features = [\"time\"] }\n",
        )
    };
    let manifest = format!(
        "[package]\nname = \"{package_name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n\n[dependencies]\n{dependencies}{}\n\n{PROFILES}",
        dependency(project, "scafra", &selected)?,
    );
    Ok(vec![
        ("Cargo.toml", manifest),
        ("src/main.rs", main.to_owned()),
        ("application.yaml", configuration.to_owned()),
        (".gitignore", "/target\n".to_owned()),
        ("README.md", readme.replace("{{NAME}}", package_name)),
    ])
}

fn add_web_files(files: &mut Vec<(&'static str, String)>) {
    files.extend([
        (
            "src/main/beans/greeting_prefix.rs",
            r#"use scafra::prelude::*;

pub struct GreetingPrefix(pub String);

#[provides]
pub fn greeting_prefix() -> GreetingPrefix {
    GreetingPrefix(String::from("Hello,"))
}
"#
            .to_owned(),
        ),
        (
            "src/main/services/hello_service.rs",
            r#"use scafra::prelude::*;

use crate::beans::greeting_prefix::GreetingPrefix;

#[service]
pub struct HelloService {
    prefix: GreetingPrefix,
}

impl HelloService {
    pub fn greet(&self, name: &str) -> String {
        format!("{} {name}!", self.prefix.0)
    }
}
"#
            .to_owned(),
        ),
        (
            "src/main/controllers/hello_controller.rs",
            r#"use scafra::prelude::*;

use std::sync::Arc;

use crate::services::hello_service::HelloService;

#[controller("/")]
pub struct HelloController {
    service: Arc<HelloService>,
}

#[routes]
impl HelloController {
    #[get("/hello/{name}")]
    pub async fn hello(&self, name: Path<String>) -> String {
        self.service.greet(&name)
    }
}

#[controller("/")]
pub struct RepeatedHelloController {
    service: Arc<HelloService>,
}

#[routes]
impl RepeatedHelloController {
    #[get("/hello-again/{name}")]
    pub async fn hello_again(&self, name: Path<String>) -> String {
        self.service.greet(&name)
    }
}
"#
            .to_owned(),
        ),
    ]);
}

/// `Schema` puts the type in the description of the API.
fn model(name: &str, fields: &str, has_openapi: bool) -> String {
    let (imports, derives) = if has_openapi {
        ("use scafra::prelude::*;\n", "Debug, Serialize, Schema")
    } else {
        ("", "Debug, Serialize")
    };
    format!("{imports}use serde::Serialize;\n\n#[derive({derives})]\npub struct {name} {{\n{fields}}}\n")
}

fn add_api_files(files: &mut Vec<(&'static str, String)>, has_openapi: bool) {
    files.extend([
        (
            "src/main/models/greeting.rs",
            model("Greeting", "    pub message: String,\n", has_openapi),
        ),
        (
            "src/main/services/greeting_service.rs",
            r#"use scafra::prelude::*;

#[service]
pub struct GreetingService;

impl GreetingService {
    pub fn greet(&self, name: &str) -> String {
        format!("Hello, {name}!")
    }
}
"#
            .to_owned(),
        ),
        (
            "src/main/controllers/greeting_controller.rs",
            r#"use scafra::prelude::*;

use crate::models::greeting::Greeting;
use crate::services::greeting_service::GreetingService;

#[controller("/api")]
pub struct GreetingController {
    service: GreetingService,
}

#[routes]
impl GreetingController {
    #[get("/greetings/{name}")]
    pub async fn greeting(&self, name: Path<String>) -> Json<Greeting> {
        Json(Greeting {
            message: self.service.greet(&name),
        })
    }
}
"#
            .to_owned(),
        ),
    ]);
}

/// The route `/health` of `scafra new --kind service`.
pub(crate) const HEALTH_CONTROLLER_PATH: &str = "src/main/controllers/health_controller.rs";

/// What `scafra new --kind service` writes, the same since 2.0.0.
/// `scafra add actuator` removes it when it is unchanged: `scafra-actuator`
/// has a `/health` of its own. Keep the text of older versions when this
/// changes.
pub(crate) const HEALTH_CONTROLLER: &str = r#"use scafra::prelude::*;

#[controller("/")]
pub struct HealthController;

#[routes]
impl HealthController {
    #[get("/health")]
    pub async fn health(&self) -> &'static str {
        "ok"
    }
}
"#;

fn add_service_files(files: &mut Vec<(&'static str, String)>) {
    files.push((HEALTH_CONTROLLER_PATH, HEALTH_CONTROLLER.to_owned()));
}

fn add_monolith_files(files: &mut Vec<(&'static str, String)>, has_openapi: bool) {
    files.extend([
        (
            "src/main/modules/catalog/catalog_model.rs",
            model(
                "CatalogItem",
                "    pub id: u32,\n    pub name: String,\n",
                has_openapi,
            ),
        ),
        (
            "src/main/modules/catalog/catalog_service.rs",
            r#"use scafra::prelude::*;

use super::catalog_model::CatalogItem;

#[service]
pub struct CatalogService;

impl CatalogService {
    pub fn items(&self) -> Vec<CatalogItem> {
        vec![
            CatalogItem {
                id: 1,
                name: "Notebook".to_owned(),
            },
            CatalogItem {
                id: 2,
                name: "Pen".to_owned(),
            },
        ]
    }
}
"#
            .to_owned(),
        ),
        (
            "src/main/modules/catalog/catalog_controller.rs",
            r#"use scafra::prelude::*;

use super::{
    catalog_model::CatalogItem,
    catalog_service::CatalogService,
};

#[controller("/catalog")]
pub struct CatalogController {
    service: CatalogService,
}

#[routes]
impl CatalogController {
    #[get("/items")]
    pub async fn items(&self) -> Json<Vec<CatalogItem>> {
        Json(self.service.items())
    }
}
"#
            .to_owned(),
        ),
    ]);
}

fn project_readme(kind: ApplicationKind) -> String {
    const TEMPLATE: &str = r#"# Scafra {{KIND}} application

Made by `scafra new` as {{DESCRIPTION}}.

## Run it

```bash
scafra dev           # starts again when a file changes
```

`GET {{ROUTE}}` answers {{RESPONSE_FORMAT}}:

```bash
curl http://127.0.0.1:8080{{ROUTE}}
```

```text
{{RESPONSE}}
```

Without the command of Scafra, `cargo run` starts it as well.

## Change it

- Put code in `src/main/`. Its files are found when the application is built, so
  they need no `mod` line.
- `scafra generate --help` writes routes, services, jobs and tests.
- `scafra catalog` lists what `scafra add` can add, such as a database, logins,
  mail and API documentation.
- `scafra test` runs the tests, and `scafra doctor` finds what is wrong.

## Settings

They are in `src/resources/application.yaml`. The environment wins over the file:

```bash
SCAFRA_SERVER_PORT=9000 cargo run
```

In production, start the program with its own folder of settings, and never put
secrets in files that are committed:

```bash
SCAFRA_CONFIG_DIR=/etc/my-app/config SCAFRA_PROFILE=production ./my-app
```

The [configuration reference](https://github.com/Scafra/Scafra/blob/main/docs/configuration-reference.md)
has every key.
"#;
    TEMPLATE
        .replace("{{KIND}}", kind.as_str())
        .replace("{{DESCRIPTION}}", kind.description())
        .replace("{{ROUTE}}", kind.route())
        .replace("{{RESPONSE_FORMAT}}", kind.response_format())
        .replace("{{RESPONSE}}", kind.sample_response())
}
