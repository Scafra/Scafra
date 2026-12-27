//! `scafra add`: a part of Scafra with its settings and an example.

use std::fs;

use anyhow::{Context, Result};
use clap::ValueEnum;

use crate::{
    ci::{Ci, Database},
    project::Project,
    templates::{HTMX, HTMX_LICENSE},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum Part {
    /// A PostgreSQL database.
    Postgres,
    /// A MySQL or MariaDB database.
    Mysql,
    /// A database in a file.
    Sqlite,
    /// The API description and a page to try it.
    Openapi,
    /// Routes are closed until you open them.
    Security,
    /// Sign-in with tokens from an identity provider.
    Jwks,
    /// Health, information and metrics.
    Actuator,
    /// Redis or Valkey.
    Redis,
    /// Logins in a cookie, with `scafra-session`.
    Sessions,
    /// Users with a password, and codes from a phone.
    Accounts,
    /// Login at an identity provider, with `scafra-security-oidc`.
    Oidc,
    /// Login with a company account in Active Directory or LDAP, with
    /// `scafra-security-ldap`.
    Ldap,
    /// Login at a company with SAML 2.0, with `scafra-security-saml`.
    Saml,
    /// Pages of HTML, forms and HTMX, with `scafra-views`.
    #[value(alias = "htmx")]
    Views,
    /// Mail, with `scafra-mail`.
    Mail,
    /// Logs, metrics and traces to an OpenTelemetry collector.
    Telemetry,
    /// Pages that show what the application does, while you develop.
    Devui,
    /// Pages for people who look after the data and the jobs, with
    /// `scafra-admin`.
    Admin,
    /// Work by the clock, with `#[scheduled]`.
    #[value(alias = "scheduler")]
    Jobs,
    /// Large runs that go on where they stopped, with `scafra-batch`.
    Batch,
    /// Switches that change while the application runs, with `scafra-flags`.
    Flags,
    /// Columns and fields with dates and times.
    Chrono,
    /// Columns and fields with UUIDs.
    Uuid,
    /// Clients for other services, written as a trait, with `scafra-client`.
    Client,
    /// The results of functions are remembered, with `scafra-cache`.
    Cache,
    /// Messages between services, with `scafra-messaging`.
    Messaging,
    /// Messages through Apache Kafka, with `scafra-messaging-kafka`.
    Kafka,
    /// Messages through NATS JetStream, with `scafra-messaging-nats`.
    Nats,
    /// Messages through RabbitMQ, with `scafra-messaging-amqp`.
    #[value(alias = "amqp")]
    Rabbitmq,
    /// Entities of SeaORM beside repositories, with `scafra-data-seaorm`.
    Seaorm,
    /// API keys for programs, with `scafra-keys`.
    ApiKeys,
    /// Logins without a password, with `scafra-keys`.
    Passkeys,
    /// Files on disk, in S3, Azure and Google Cloud, with `scafra-storage`.
    Storage,
    /// gRPC services and clients, with `scafra-grpc`.
    Grpc,
    /// Live messages to the right users, with `scafra-channels`.
    Channels,
    /// One message by mail, inbox, webhook and live, with
    /// `scafra-notifications`.
    Notifications,
    /// The application in front of an old system, with `scafra-proxy`.
    Proxy,
    /// GraphQL, with `scafra-graphql`.
    Graphql,
    /// Pages, mail and errors in the language of the reader, with
    /// `scafra-languages`.
    Languages,
    /// Functions that AI agents can call, with `scafra-mcp`.
    Mcp,
    /// Language models and search by meaning, with `scafra-ai`.
    Ai,
    /// Settings from HashiCorp Vault and OpenBao, with `scafra-config-vault`.
    Vault,
    /// Settings from AWS Secrets Manager and Parameter Store, with
    /// `scafra-config-aws`.
    Aws,
    /// Settings from Azure Key Vault, with `scafra-config-azure`.
    Azure,
    /// Settings from Google Secret Manager, with `scafra-config-google`.
    Google,
    /// Tests with `#[scafra::test]`.
    Test,
    /// Checks of each push on GitHub.
    #[value(alias = "ci")]
    GithubActions,
    /// Checks of each push on GitLab.
    GitlabCi,
}

#[derive(Default)]
struct Recipe {
    feature: Option<&'static str>,
    /// A crate of its own, whose components are found by its name.
    library: Option<&'static str>,
    library_feature: Option<&'static str>,
    /// Top-level sections of the configuration.
    settings: &'static [(&'static str, &'static str)],
    /// A new file with an example, unless it exists.
    example: Option<(&'static str, &'static str)>,
    next: &'static str,
}

const DATABASE: &[(&str, &str)] = &[(
    "data",
    "data:\n  # In debug builds Scafra starts a database when `url` is missing. Set\n  # SCAFRA_DATA_URL in production.\n  max_connections: 10\n",
)];
const DATABASE_NEXT: &str =
    "Make a table with its routes and tests: scafra generate resource product name:string price:i64";

const SESSIONS: &[(&str, &str)] = &[(
    "security",
    "security:\n  enabled: true\n  session:\n    enabled: true\n    login_path: /login\n",
)];

/// The parts of a page that HTMX needs. Its settings let a form with mistakes
/// (status 422) replace the form.
const BASE_PAGE: &str = include_str!("../templates/views/base.html");

impl Part {
    fn recipe(self) -> Recipe {
        match self {
            Self::Postgres => Recipe {
                feature: Some("postgres"),
                settings: DATABASE,
                next: DATABASE_NEXT,
                ..Recipe::default()
            },
            Self::Mysql => Recipe {
                feature: Some("mysql"),
                settings: DATABASE,
                next: DATABASE_NEXT,
                ..Recipe::default()
            },
            Self::Sqlite => Recipe {
                feature: Some("sqlite"),
                settings: DATABASE,
                next: DATABASE_NEXT,
                ..Recipe::default()
            },
            Self::Openapi => Recipe {
                feature: Some("openapi"),
                next: "Start the application and open /docs. Types in routes need `#[derive(Schema)]`.",
                ..Recipe::default()
            },
            Self::Security => Recipe {
                feature: Some("security"),
                settings: &[(
                    "security",
                    "security:\n  enabled: true\n  # Set the token with SCAFRA_SECURITY_BEARER_TOKEN.\n",
                )],
                next: "Open a route to everyone with `#[public]`, or ask for a role with `#[roles(\"admin\")]`.",
                ..Recipe::default()
            },
            Self::Jwks => Recipe {
                feature: Some("jwks"),
                settings: &[(
                    "security",
                    "security:\n  enabled: true\n  jwt:\n    enabled: true\n    # The address of your identity provider, for example\n    # https://login.example.com/realms/shop\n    # issuer: \n    # audience: \n",
                )],
                next: "Set `security.jwt.issuer` and `security.jwt.audience`.",
                ..Recipe::default()
            },
            Self::Actuator => Recipe {
                feature: Some("actuator"),
                settings: &[("actuator", "actuator:\n  endpoints: [health, live, ready]\n")],
                next: "Start the application and open /health.",
                ..Recipe::default()
            },
            Self::Redis => Recipe {
                library: Some("scafra-redis"),
                settings: &[(
                    "redis",
                    "redis:\n  # In debug builds Scafra starts a server when `url` is missing. Set\n  # SCAFRA_REDIS_URL in production.\n  connections: 4\n",
                )],
                next: "Take `scafra_redis::Redis` in a component.",
                ..Recipe::default()
            },
            Self::Sessions => Recipe {
                feature: Some("security"),
                library: Some("scafra-session"),
                settings: SESSIONS,
                next: "Take `scafra_session::Session` in the route that checks the login, and call `session.login(user)`.",
                ..Recipe::default()
            },
            Self::Accounts => Recipe {
                feature: Some("accounts"),
                settings: &[("security", "security:\n  enabled: true\n")],
                next: "Take `Passwords` in a component. `scafra new --kind fullstack` has all the pages that users need.",
                ..Recipe::default()
            },
            Self::Oidc => Recipe {
                feature: Some("security"),
                library: Some("scafra-security-oidc"),
                settings: &[
                    (
                        "security",
                        "security:\n  enabled: true\n  session:\n    enabled: true\n    login_path: /login/oidc\n",
                    ),
                    (
                        "oidc",
                        "oidc:\n  # Set the secret with SCAFRA_OIDC_CLIENT_SECRET.\n  issuer: https://login.example.com/realms/shop\n  client_id: shop\n  address: http://127.0.0.1:8080\n",
                    ),
                ],
                next: "Register the address `/login/oidc/callback` at the provider, and set `oidc.issuer` and `oidc.client_id`.",
                ..Recipe::default()
            },
            Self::Ldap => Recipe {
                feature: Some("security"),
                library: Some("scafra-security-ldap"),
                settings: &[
                    (
                        "security",
                        "security:\n  enabled: true\n  session:\n    enabled: true\n    login_path: /login/ldap\n",
                    ),
                    (
                        "ldap",
                        "ldap:\n  # In debug builds Scafra starts OpenLDAP when `urls` is missing, with these\n  # users and their groups. The password is `password`.\n  dev_users:\n    ada: [Shop staff]\n  # The groups that give each role.\n  roles:\n    clerk: [Shop staff]\n  # kind: active_directory\n  # urls: [ldaps://dc1.example.com]\n  # base: dc=example,dc=com\n  # Set the password with SCAFRA_LDAP_BIND_PASSWORD.\n  # bind_dn: cn=shop,ou=services,dc=example,dc=com\n",
                    ),
                ],
                next: "Start the application and open /login/ldap. Set `ldap.urls`, `ldap.base` and `ldap.bind_dn` for your own directory.",
                ..Recipe::default()
            },
            Self::Saml => Recipe {
                feature: Some("security"),
                library: Some("scafra-security-saml"),
                settings: &[
                    (
                        "security",
                        "security:\n  enabled: true\n  session:\n    enabled: true\n    login_path: /login/saml\n",
                    ),
                    (
                        "saml",
                        "saml:\n  address: http://127.0.0.1:8080\n  # In debug builds Scafra starts Keycloak when `metadata` is missing, with\n  # these users and their roles. The password is `password`.\n  dev_users:\n    ada: [clerk]\n  # metadata: https://login.example.com/federationmetadata.xml\n",
                    ),
                ],
                next: "Give the provider the address `/login/saml/metadata`, and set `saml.address` and `saml.metadata`.",
                ..Recipe::default()
            },
            Self::Views => Recipe {
                feature: Some("web"),
                library: Some("scafra-views"),
                next: "Return `View(page)` from a route, where `page` has `#[derive(askama::Template)]` and `#[template(path = \"page.html\")]`.",
                ..Recipe::default()
            },
            Self::Mail => Recipe {
                feature: Some("worker"),
                library: Some("scafra-mail"),
                settings: &[(
                    "mail",
                    "mail:\n  # Mail is kept and shown at /_scafra while you develop. Set\n  # SCAFRA_MAIL_URL in production: smtp://user:password@host:587\n  from: My application <no-reply@example.com>\n",
                )],
                next: "Take `scafra_mail::Mailer` in a component, and send `Mail::to(\"ada@example.com\")`.",
                ..Recipe::default()
            },
            Self::Telemetry => Recipe {
                feature: Some("telemetry"),
                settings: &[(
                    "telemetry",
                    "telemetry:\n  enabled: true\n  # Where the collector takes OTLP over HTTP.\n  endpoint: http://127.0.0.1:4318\n",
                )],
                next: "Start a collector, or set `telemetry.enabled: false` while you develop.",
                ..Recipe::default()
            },
            Self::Devui => Recipe {
                feature: Some("devui"),
                next: "Start the application and open /_scafra. It is not part of a release build.",
                ..Recipe::default()
            },
            Self::Admin => Recipe {
                feature: Some("security"),
                library: Some("scafra-admin"),
                settings: SESSIONS,
                next: "Return `scafra_admin::Admin` from a function with `#[provides]`, sign in as a user with the role `admin`, and open /admin.",
                ..Recipe::default()
            },
            Self::Jobs => Recipe {
                feature: Some("jobs"),
                settings: &[(
                    "jobs",
                    "jobs:\n  # For cron expressions without a time zone.\n  timezone: UTC\n",
                )],
                next: "Write a job: scafra generate job clean-up",
                ..Recipe::default()
            },
            Self::Batch => Recipe {
                feature: Some("jobs"),
                library: Some("scafra-batch"),
                next: "Take `scafra_batch::Batches` in a `#[job]`, and call `batches.batch(name, key).run(source, save)`. It needs a database.",
                ..Recipe::default()
            },
            Self::Flags => Recipe {
                library: Some("scafra-flags"),
                example: Some((
                    "src/flags.rs",
                    "use scafra::prelude::*;\nuse scafra_flags::Flags;\n\nscafra_flags::flags! {\n    /// The new greeting.\n    pub NEW_GREETING: bool = false;\n}\n\n#[get(\"/greeting\")]\nasync fn greeting(flags: Flags) -> &'static str {\n    if flags.is_on(&NEW_GREETING) {\n        \"Hello, and welcome!\"\n    } else {\n        \"Hello\"\n    }\n}\n",
                )),
                next: "Turn a flag on with `flags.rules.new_greeting: { percent: 10 }` in the configuration, or at /_scafra while the application runs.",
                ..Recipe::default()
            },
            Self::Chrono => Recipe {
                feature: Some("chrono"),
                next: "Use `scafra::data::chrono::{DateTime, Utc}` in a table.",
                ..Recipe::default()
            },
            Self::Uuid => Recipe {
                feature: Some("uuid"),
                next: "Use `scafra::data::uuid::Uuid` in a table.",
                ..Recipe::default()
            },
            Self::Client => Recipe {
                library: Some("scafra-client"),
                settings: &[(
                    "clients",
                    "clients:\n  # The name in `#[http_client(\"payments\")]`.\n  payments:\n    url: http://127.0.0.1:9000\n",
                )],
                next: "Write a trait with `#[http_client(\"payments\")]`, or have it written: scafra openapi client --language rust --from openapi.json",
                ..Recipe::default()
            },
            Self::Cache => Recipe {
                library: Some("scafra-cache"),
                settings: &[(
                    "cache",
                    "cache:\n  # `redis` is shared by all instances. It needs `scafra add redis`.\n  store: local\n  ttl_seconds: 300\n",
                )],
                next: "Write `#[cached(\"prices\", key = item)]` on a method of a component, and `#[cache_evict(...)]` where the value changes.",
                ..Recipe::default()
            },
            Self::Messaging => Recipe {
                library: Some("scafra-messaging"),
                next: "Send a type with `#[derive(Message)]`, and take it with `#[on_message]`. Messages stay in the process until you add kafka, nats or rabbitmq.",
                ..Recipe::default()
            },
            Self::Kafka => Recipe {
                library: Some("scafra-messaging-kafka"),
                settings: &[(
                    "kafka",
                    "kafka:\n  # In debug builds Scafra starts a broker when `brokers` is missing. Set\n  # SCAFRA_KAFKA_BROKERS in production.\n  partitions: 3\n",
                )],
                next: "Building it needs cmake and a C compiler. The code is the same for every broker.",
                ..Recipe::default()
            },
            Self::Nats => Recipe {
                library: Some("scafra-messaging-nats"),
                settings: &[(
                    "nats",
                    "nats:\n  # In debug builds Scafra starts a server when `url` is missing. Set\n  # SCAFRA_NATS_URL in production.\n  max_age_days: 7\n",
                )],
                next: "The code is the same for every broker.",
                ..Recipe::default()
            },
            Self::Rabbitmq => Recipe {
                library: Some("scafra-messaging-amqp"),
                settings: &[(
                    "amqp",
                    "amqp:\n  # In debug builds Scafra starts a server when `url` is missing. Set\n  # SCAFRA_AMQP_URL in production.\n  queue_type: quorum\n",
                )],
                next: "The code is the same for every broker.",
                ..Recipe::default()
            },
            Self::Seaorm => Recipe {
                library: Some("scafra-data-seaorm"),
                next: "Take `scafra_data_seaorm::Orm` in a component, and give `&self.orm` to SeaORM. `#[transactional]` covers both.",
                ..Recipe::default()
            },
            Self::ApiKeys => Recipe {
                feature: Some("security"),
                library: Some("scafra-keys"),
                settings: &[(
                    "security",
                    "security:\n  enabled: true\n  api_keys:\n    enabled: true\n",
                )],
                next: "Take `scafra_keys::ApiKeys` in the route that makes a key for the user, who signs in another way. The key is shown once.",
                ..Recipe::default()
            },
            Self::Passkeys => Recipe {
                feature: Some("security"),
                library: Some("scafra-keys"),
                library_feature: Some("passkeys"),
                settings: &[
                    (
                        "security",
                        "security:\n  enabled: true\n  session:\n    enabled: true\n    login_path: /login\n",
                    ),
                    (
                        "passkeys",
                        "passkeys:\n  # The domain that users see. Their passkeys work there only.\n  domain: localhost\n  origins: [\"http://localhost:8080\"]\n  name: My application\n",
                    ),
                ],
                next: "Take `scafra_keys::Passkeys` in the routes for registration and login. Set `passkeys.domain` before the first user registers.",
                ..Recipe::default()
            },
            Self::Storage => Recipe {
                library: Some("scafra-storage"),
                settings: &[(
                    "storage",
                    "storage:\n  # Without a `url`, files are in .scafra/storage while you develop. Set\n  # SCAFRA_STORAGE_URL in production: file:/var/lib/shop, or s3://my-bucket\n  # with the feature `s3` of `scafra-storage`.\n  disks: {}\n",
                )],
                next: "Take `scafra_storage::Storage` in a route, and call `receive` with an `Upload` or `download`.",
                ..Recipe::default()
            },
            Self::Grpc => Recipe {
                library: Some("scafra-grpc"),
                next: "Put `.proto` files in proto/, build them with `scafra-grpc-build` in build.rs, and return `scafra_grpc::routes(...)` from a `#[router]`.",
                ..Recipe::default()
            },
            Self::Channels => Recipe {
                library: Some("scafra-channels"),
                next: "Write a component with `ChannelRule` that says who may follow, and send with `Channels`. With more than one instance, run `scafra add redis` too.",
                ..Recipe::default()
            },
            Self::Notifications => Recipe {
                library: Some("scafra-notifications"),
                settings: &[(
                    "mail",
                    "mail:\n  # Mail is kept and shown at /_scafra while you develop. Set\n  # SCAFRA_MAIL_URL in production: smtp://user:password@host:587\n  from: My application <no-reply@example.com>\n",
                )],
                next: "Implement `Notification` for a type, and send it with `scafra_notifications::Notifications`.",
                ..Recipe::default()
            },
            Self::Proxy => Recipe {
                library: Some("scafra-proxy"),
                settings: &[(
                    "proxy",
                    "proxy:\n  # The old system. It gets each request that no route here takes.\n  url: http://127.0.0.1:9000\n",
                )],
                next: "Take over one route at a time. `scafra generate from-openapi` writes them from a description of the old system.",
                ..Recipe::default()
            },
            Self::Graphql => Recipe {
                library: Some("scafra-graphql"),
                example: Some((
                    "src/graph.rs",
                    include_str!("../templates/graphql/graph.rs.txt"),
                )),
                next: "Start the application and open /graphql. See the documentation of `scafra-graphql` for errors and who may ask.",
                ..Recipe::default()
            },
            Self::Languages => Recipe {
                library: Some("scafra-languages"),
                example: Some((
                    "src/languages.rs",
                    include_str!("../templates/languages/languages.rs.txt"),
                )),
                next: "Write your messages in locales/. The errors of the framework are already translated. See the documentation of `scafra-languages`.",
                ..Recipe::default()
            },
            Self::Mcp => Recipe {
                library: Some("scafra-mcp"),
                example: Some((
                    "src/tools.rs",
                    "use scafra::Clock;\nuse scafra_mcp::{tool, Nothing};\n\n/// Tells the time now, in milliseconds since 1970.\n#[tool(read_only)]\nasync fn time_now(_: &Nothing, clock: Clock) -> String {\n    clock.unix_millis().to_string()\n}\n",
                )),
                next: "Agents connect to `/mcp`. See the documentation of `scafra-mcp` for who may call.",
                ..Recipe::default()
            },
            Self::Ai => Recipe {
                library: Some("scafra-ai"),
                settings: &[(
                    "ai",
                    "ai:\n  # Set the key with SCAFRA_AI_API_KEY.\n  provider: anthropic\n  model: claude-opus-5-6\n  effort: medium\n  # Another Claude answers when this one declines.\n  refusal_fallback: true\n  # A model on this computer, with Ollama:\n  # provider: compatible\n  # url: http://127.0.0.1:11434/v1\n  # model: llama3.2\n",
                )],
                example: Some((
                    "src/summary.rs",
                    "use scafra::prelude::*;\nuse scafra_ai::Ai;\n\n/// Sums a text up. Every call costs money, so there is a limit.\n#[post(\"/summary\")]\n#[limits(rate = \"10/1m\")]\nasync fn summary(ai: Ai, text: String) -> Result<String> {\n    let answer = ai\n        .prompt(text)\n        .system(\"Sum the text up in one sentence.\")\n        .send()\n        .await?;\n    Ok(answer.text)\n}\n",
                )),
                next: "Set SCAFRA_AI_API_KEY and start the application. In tests `scafra_ai::FakeAi` answers.",
                ..Recipe::default()
            },
            Self::Vault => Recipe {
                library: Some("scafra-config-vault"),
                settings: &[(
                    "scafra",
                    "scafra:\n  import:\n    - vault:secret/data/shop\n",
                )],
                next: "Set VAULT_ADDR and VAULT_TOKEN where the application runs, or VAULT_ROLE in Kubernetes.",
                ..Recipe::default()
            },
            Self::Aws => Recipe {
                library: Some("scafra-config-aws"),
                settings: &[(
                    "scafra",
                    "scafra:\n  import:\n    - aws-secret:shop/production\n",
                )],
                next: "The application signs in as the machine or the pod that it runs on. `aws-parameters:/shop/` reads Parameter Store.",
                ..Recipe::default()
            },
            Self::Azure => Recipe {
                library: Some("scafra-config-azure"),
                settings: &[(
                    "scafra",
                    "scafra:\n  import:\n    - azure-secrets:my-vault\n",
                )],
                next: "Write the name of your vault. Two hyphens in the name of a secret are a dot: `data--url` is `data.url`. The application signs in with its managed identity.",
                ..Recipe::default()
            },
            Self::Google => Recipe {
                library: Some("scafra-config-google"),
                settings: &[(
                    "scafra",
                    "scafra:\n  import:\n    - google-secret:my-project/shop\n",
                )],
                next: "Write the project and the secret. The secret is JSON. The application signs in as the service account that it runs as.",
                ..Recipe::default()
            },
            Self::Test => Recipe {
                example: Some((
                    "src/tests.rs",
                    "use scafra::test::TestApp;\n\n#[scafra::test]\nasync fn an_unknown_page_is_not_found(app: TestApp) {\n    app.get(\"/no-such-page\").await.assert_status(404);\n}\n",
                )),
                next: "Run it: scafra test",
                ..Recipe::default()
            },
            Self::GithubActions | Self::GitlabCi => Recipe {
                next: "They run cargo fmt, clippy and the tests. Try them here first.",
                ..Recipe::default()
            },
        }
    }

    const fn is_database(self) -> bool {
        matches!(self, Self::Postgres | Self::Mysql | Self::Sqlite)
    }
}

/// The page of the documentation with the same list.
const PAGE: &str = "# Catalogue

What `scafra add <name>` can add to an application. `scafra catalog` shows the
same list: both are written from the command itself.
";

/// The parts that can be added: for a terminal, or as a page.
pub(crate) fn catalog(markdown: bool) -> String {
    let mut text = String::new();
    if markdown {
        text.push_str(PAGE);
        text.push_str("\n| Name | What it adds | Crate |\n|---|---|---|\n");
    }
    for part in Part::value_variants() {
        let Some(value) = part.to_possible_value() else {
            continue;
        };
        let about = value
            .get_help()
            .map(ToString::to_string)
            .unwrap_or_default();
        let name = value.get_name();
        if markdown {
            // The crate has a column of its own.
            let about = about.split(", with `scafra-").next().unwrap_or_default();
            let library = part
                .recipe()
                .library
                .map_or_else(|| "`scafra`".to_owned(), |name| format!("`{name}`"));
            text.push_str(&format!("| `{name}` | {about} | {library} |\n"));
        } else {
            text.push_str(&format!("{name:16} {about}\n"));
        }
    }
    text
}

pub(crate) fn add(project: &Project, parts: &[Part]) -> Result<()> {
    let mut project = project.clone();
    for part in parts {
        let recipe = part.recipe();
        if let Some(feature) = recipe.feature {
            if project.add_feature(feature)? {
                println!("Cargo.toml: the feature `{feature}`");
            } else {
                println!("Cargo.toml: `{feature}` was there already");
            }
        }
        if let Some(library) = recipe.library {
            project.add_library(library);
            if let Some(feature) = recipe.library_feature {
                project.add_library_feature(library, feature)?;
            }
            println!("Cargo.toml: `{library}`");
        }
        if *part == Part::Test {
            project.add_test_support()?;
        }
        let ci = match part {
            Part::GithubActions => Ci::Github,
            Part::GitlabCi => Ci::Gitlab,
            _ => Ci::None,
        };
        let database = match () {
            () if project.has_feature("mysql") => Database::Mysql,
            () if project.has_feature("sqlite") || !project.has_database() => Database::None,
            () => Database::Postgres,
        };
        if let Some((path, text)) = ci.file(database) {
            add_file(&project, path, &text)?;
        }
        if *part == Part::Views {
            project.add_dependency("askama", "0.16", &[]);
            add_file(&project, "templates/base.html", BASE_PAGE)?;
            add_file(&project, "static/htmx.min.js", HTMX)?;
            add_file(&project, "static/htmx.LICENSE", HTMX_LICENSE)?;
            add_file(&project, "static/app.css", "")?;
            add_build_script(&mut project)?;
        }
        if *part == Part::Passkeys {
            project.add_library("scafra-session");
        }
        if matches!(
            part,
            Part::Sessions | Part::Oidc | Part::Ldap | Part::Saml | Part::Admin | Part::Passkeys
        ) && project.has_database()
        {
            // A login is then the same for all instances, and survives a restart.
            project.add_library("scafra-session");
            project.add_library_feature("scafra-session", "database")?;
        }
        if *part == Part::Admin {
            project.add_library("scafra-session");
        }
        if *part == Part::Flags && project.has_database() {
            // Every instance then sees a change.
            project.add_library_feature("scafra-flags", "database")?;
        }
        if *part == Part::Ai && project.has_database() {
            project.add_library_feature("scafra-ai", "documents")?;
        }
        if matches!(
            part,
            Part::Messaging | Part::Kafka | Part::Nats | Part::Rabbitmq
        ) {
            project.add_library("scafra-messaging");
            if project.has_database() {
                // A message is then saved with what it is about.
                project.add_library_feature("scafra-messaging", "outbox")?;
            }
        }
        if *part == Part::Seaorm {
            project.add_dependency("sea-orm", "2", &[]);
            for database in ["postgres", "mysql", "sqlite"] {
                if project.has_feature(database) {
                    project.add_library_feature("scafra-data-seaorm", database)?;
                }
            }
            if project.has_feature("starter-api") {
                project.add_library_feature("scafra-data-seaorm", "postgres")?;
            }
        }
        if *part == Part::Languages {
            add_file(&project, "locales/en.ftl", "greeting = Hello, { $name }!\n")?;
            add_file(&project, "locales/da.ftl", "greeting = Hej, { $name }!\n")?;
        }
        if *part == Part::Graphql {
            // Its macros write the name of the crate.
            project.add_dependency("async-graphql", "7.2", &[]);
        }
        if *part == Part::Notifications {
            project.add_library("scafra-mail");
        }
        // Libraries that can work together do so when both are there.
        for (library, feature, other) in [
            ("scafra-redis", "cache", "scafra-cache"),
            ("scafra-redis", "channels", "scafra-channels"),
            ("scafra-notifications", "live", "scafra-channels"),
            ("scafra-ai", "tools", "scafra-mcp"),
        ] {
            if project.has_library(library) && project.has_library(other) {
                project.add_library_feature(library, feature)?;
            }
        }
        if part.is_database() {
            add_build_script(&mut project)?;
        }
        project.save_manifest()?;
        add_settings(&project, recipe.settings)?;
        if let Some((path, text)) = recipe.example {
            add_example(&project, path, text)?;
        }
        println!("{}", recipe.next);
    }
    Ok(())
}

/// Migrations are part of the program, so a new one must start a new build.
fn add_build_script(project: &mut Project) -> Result<()> {
    let path = project.root().join("build.rs");
    if path.exists() {
        return Ok(());
    }
    project.add_build_support();
    fs::write(&path, include_str!("../templates/crud/build.rs.txt"))
        .with_context(|| format!("could not write {}", path.display()))?;
    println!("build.rs: a new migration starts a new build");
    Ok(())
}

/// Adds the sections that are missing. What the developer wrote stays.
fn add_settings(project: &Project, settings: &[(&str, &str)]) -> Result<()> {
    if settings.is_empty() {
        return Ok(());
    }
    let path = project.configuration();
    let mut text = if path.is_file() {
        fs::read_to_string(&path).with_context(|| format!("could not read {}", path.display()))?
    } else {
        String::new()
    };
    for (section, addition) in settings {
        if has_section(&text, section) {
            println!(
                "{}: `{section}` was there already, and is not changed. It needs:\n\n{addition}",
                path.display()
            );
            continue;
        }
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(addition);
        println!("{}: `{section}`", path.display());
    }
    fs::write(&path, text).with_context(|| format!("could not write {}", path.display()))
}

fn has_section(text: &str, section: &str) -> bool {
    text.lines().any(|line| {
        line.strip_prefix(section)
            .is_some_and(|rest| rest.trim_start().starts_with(':') || rest.starts_with('.'))
    })
}

fn add_file(project: &Project, path: &str, text: &str) -> Result<()> {
    let file = project.root().join(path);
    if file.exists() {
        println!("{path}: was there already, and is not changed");
        return Ok(());
    }
    if let Some(directory) = file.parent() {
        fs::create_dir_all(directory)
            .with_context(|| format!("could not make {}", directory.display()))?;
    }
    fs::write(&file, text).with_context(|| format!("could not write {}", file.display()))?;
    println!("{path}");
    Ok(())
}

fn add_example(project: &Project, path: &str, text: &str) -> Result<()> {
    let file = project.root().join(path);
    if file.exists() {
        println!("{path}: was there already, and is not changed");
        return Ok(());
    }
    fs::write(&file, text).with_context(|| format!("could not write {}", file.display()))?;
    let module = file
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    project.add_module(module, module == "tests")?;
    println!("{path}: an example");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_catalogue_of_the_documentation_is_that_of_the_command() {
        let page = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/catalogue.md");
        assert_eq!(
            fs::read_to_string(page).unwrap(),
            catalog(true),
            "write it again: scafra catalog --markdown > docs/catalogue.md"
        );
    }

    #[test]
    fn the_error_codes_of_the_documentation_are_those_of_the_command() {
        let page = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/error-codes.md");
        assert_eq!(
            fs::read_to_string(page).unwrap(),
            crate::explain::ERRORS,
            "copy crates/scafra-cli/src/errors.md to docs/error-codes.md"
        );
    }

    #[test]
    fn a_section_is_found_at_the_start_of_a_line_only() {
        assert!(has_section("server:\n  port: 1\ndata:\n", "data"));
        assert!(has_section("data.url: x\n", "data"));
        assert!(!has_section("reports:\n  data: 1\ndatabase: 2\n", "data"));
    }
}
