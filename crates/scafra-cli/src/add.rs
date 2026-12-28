//! `scafra add`: a part of Scafra with its settings and an example.

use std::{
    fs,
    io::{self, BufRead, IsTerminal, Write},
    path::Path,
};

use anyhow::{bail, Context, Result};
use clap::ValueEnum;

use crate::{
    ci::{Ci, Database},
    project::Project,
    templates::{HEALTH_CONTROLLER, HEALTH_CONTROLLER_PATH, HTMX, HTMX_LICENSE},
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
    /// Sections of the profiles `dev` and `test` only, so that the application
    /// starts and its tests pass before it is set up for production.
    development: &'static [(&'static str, &'static str)],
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

/// A token that is only good on the computer of the developer, as in
/// `scafra new --kind crud`.
const DEVELOPMENT_TOKEN: &[(&str, &str)] = &[(
    "security",
    "security:\n  # Only for your own computer. Production needs SCAFRA_SECURITY_BEARER_TOKEN.\n  bearer_token: dev-token\n",
)];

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
                development: DEVELOPMENT_TOKEN,
                next: "Open a route to everyone with `#[public]`, or ask for a role with `#[roles(\"admin\")]`. While you develop, send `Authorization: Bearer dev-token`: change it with `security.bearer_token` in application-dev.yaml and application-test.yaml. In production set SCAFRA_PROFILE=production and `security.bearer_token` with SCAFRA_SECURITY_BEARER_TOKEN.",
                ..Recipe::default()
            },
            Self::Jwks => Recipe {
                feature: Some("jwks"),
                settings: &[(
                    "security",
                    "security:\n  enabled: true\n  jwt:\n    enabled: true\n    # Your identity provider, for example:\n    # issuer_uri: https://login.example.com/realms/shop\n    # audiences: [shop]\n",
                )],
                development: &[(
                    "security",
                    "security:\n  # Only for your own computer: a token instead of the identity provider.\n  bearer_token: dev-token\n  jwt:\n    enabled: false\n",
                )],
                next: "Set `security.jwt.issuer_uri` and `security.jwt.audiences`: the application does not start in production without them. While you develop, send `Authorization: Bearer dev-token`: application-dev.yaml and application-test.yaml set `security.bearer_token` and `security.jwt.enabled: false`.",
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
                development: DEVELOPMENT_TOKEN,
                next: "Take `Passwords` in a component. `scafra new --kind fullstack` has all the pages that users need. While you develop, send `Authorization: Bearer dev-token`: change it with `security.bearer_token` in application-dev.yaml and application-test.yaml. In production set SCAFRA_PROFILE=production and `security.bearer_token` with SCAFRA_SECURITY_BEARER_TOKEN, or turn on `security.session`.",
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
                next: "Take `scafra_batch::Batches` in a `#[job]`, and call `batches.batch(name, key).run(source, save)`.",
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
                next: "The application does not start until `ai.api_key` is set, best with SCAFRA_AI_API_KEY, or `ai.provider: compatible` and `ai.url` name a model on this computer. `ai.model` and `ai.effort` are in the configuration. In tests `scafra_ai::FakeAi` answers.",
                ..Recipe::default()
            },
            Self::Vault => Recipe {
                library: Some("scafra-config-vault"),
                settings: &[(
                    "scafra",
                    "scafra:\n  import:\n    - vault:secret/data/shop\n",
                )],
                next: "The application does not start until VAULT_ADDR and VAULT_TOKEN are set where it runs, or VAULT_ROLE in Kubernetes, and `scafra.import` names your secret instead of `vault:secret/data/shop`.",
                ..Recipe::default()
            },
            Self::Aws => Recipe {
                library: Some("scafra-config-aws"),
                settings: &[(
                    "scafra",
                    "scafra:\n  import:\n    - aws-secret:shop/production\n",
                )],
                next: "The application does not start until it can read the secret: write its name in `scafra.import` instead of `aws-secret:shop/production`, and run it where AWS credentials are found, such as the machine or the pod. `aws-parameters:/shop/` reads Parameter Store.",
                ..Recipe::default()
            },
            Self::Azure => Recipe {
                library: Some("scafra-config-azure"),
                settings: &[(
                    "scafra",
                    "scafra:\n  import:\n    - azure-secrets:my-vault\n",
                )],
                next: "The application does not start until it can read the vault: write its name in `scafra.import` instead of `azure-secrets:my-vault`, and run it where it signs in, with its managed identity or `az login`. Two hyphens in the name of a secret are a dot: `data--url` is `data.url`.",
                ..Recipe::default()
            },
            Self::Google => Recipe {
                library: Some("scafra-config-google"),
                settings: &[(
                    "scafra",
                    "scafra:\n  import:\n    - google-secret:my-project/shop\n",
                )],
                next: "The application does not start until it can read the secret: write your project and secret in `scafra.import` instead of `google-secret:my-project/shop`, and run it where it signs in, as its service account or after `gcloud auth application-default login`. The secret is JSON.",
                ..Recipe::default()
            },
            Self::Test => Recipe {
                example: Some((
                    "src/tests.rs",
                    "use scafra::test::TestApp;\n\n#[scafra::test]\nasync fn an_unknown_page_is_not_found(app: TestApp) {\n    // As a user who has signed in, so it is the same with `scafra add security`.\n    app.as_user(\"ada\")\n        .get(\"/no-such-page\")\n        .await\n        .assert_status(404);\n}\n",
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

    /// Parts whose files the build reads: migrations and templates.
    const fn needs_build_script(self) -> bool {
        self.is_database() || matches!(self, Self::Views)
    }

    const fn is_database(self) -> bool {
        matches!(self, Self::Postgres | Self::Mysql | Self::Sqlite)
    }

    /// Parts that keep what they know in tables.
    const fn needs_database(self) -> bool {
        matches!(
            self,
            Self::Admin
                | Self::Batch
                | Self::ApiKeys
                | Self::Passkeys
                | Self::Seaorm
                | Self::Notifications
        )
    }

    fn name(self) -> String {
        self.to_possible_value()
            .map(|value| value.get_name().to_owned())
            .unwrap_or_default()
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
    // Before the first part is written, as a later one may need the root of
    // the workspace.
    project.check_workspace()?;
    let interactive = io::stdin().is_terminal() && io::stdout().is_terminal();
    let parts = with_database(
        project.has_database(),
        parts,
        interactive,
        &mut io::stdin().lock(),
        &mut io::stdout(),
    )?;
    check(project, &parts)?;
    let mut project = project.clone();
    for part in &parts {
        let recipe = part.recipe();
        for note in change_manifest(&mut project, *part)? {
            println!("{note}");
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
            add_file(&project, "templates/base.html", BASE_PAGE)?;
            add_file(&project, "static/htmx.min.js", HTMX)?;
            add_file(&project, "static/htmx.LICENSE", HTMX_LICENSE)?;
            add_file(&project, "static/app.css", "")?;
        }
        if *part == Part::Languages {
            add_file(&project, "locales/en.ftl", "greeting = Hello, { $name }!\n")?;
            add_file(&project, "locales/da.ftl", "greeting = Hej, { $name }!\n")?;
        }
        if part.needs_build_script() {
            add_build_script(&project)?;
        }
        project.save_manifest()?;
        // Only once the actuator is in Cargo.toml, so that /health stays.
        if *part == Part::Actuator {
            remove_generated_health_route(&project)?;
        }
        add_settings(&project.configuration(), recipe.settings)?;
        if !recipe.development.is_empty() {
            add_development_settings(&project, recipe.development)?;
        }
        if let Some(example) = example(&project, *part) {
            add_example(&project, &example)?;
        }
        println!("{}", recipe.next);
    }
    Ok(())
}

/// Everything that can be known before a file is written, so that a part
/// stops there and not halfway with some files changed.
fn check(project: &Project, parts: &[Part]) -> Result<()> {
    // The changes of Cargo.toml, in memory only.
    let mut manifest = project.clone();
    for part in parts {
        change_manifest(&mut manifest, *part)?;
    }
    for part in parts {
        let Some(example) = example(project, *part) else {
            continue;
        };
        if project.root().join(example.path).exists()
            || project.root().join("src/main.rs").is_file()
        {
            continue;
        }
        let name = part.name();
        if project.root().join("src/lib.rs").is_file() {
            let place = if project.root().join("example/Cargo.toml").is_file() {
                "in example/, the application beside the library"
            } else {
                "in an application that uses the library"
            };
            bail!(
                "`scafra add {name}` writes an example for an application, and this is a library without src/main.rs: run it {place}; nothing was changed"
            );
        }
        bail!("`scafra add {name}` needs src/main.rs for its example; nothing was changed");
    }
    Ok(())
}

/// The changes of `Cargo.toml` for a part, and what to tell about them. They
/// are made in memory; `save_manifest` writes them.
fn change_manifest(project: &mut Project, part: Part) -> Result<Vec<String>> {
    let mut notes = Vec::new();
    let recipe = part.recipe();
    if let Some(feature) = recipe.feature {
        if project.add_feature(feature)? {
            notes.push(format!("Cargo.toml: the feature `{feature}`"));
        } else {
            notes.push(format!("Cargo.toml: `{feature}` was there already"));
        }
    }
    if let Some(library) = recipe.library {
        project.add_library(library)?;
        if let Some(feature) = recipe.library_feature {
            project.add_library_feature(library, feature)?;
        }
        notes.push(format!("Cargo.toml: `{library}`"));
    }
    if part == Part::Test {
        project.add_test_support()?;
    }
    if part == Part::Views {
        project.add_dependency("askama", "0.16", &[]);
    }
    if matches!(
        part,
        Part::Sessions | Part::Oidc | Part::Ldap | Part::Saml | Part::Admin | Part::Passkeys
    ) {
        // They keep the login in a session.
        project.add_library("scafra-session")?;
        if project.has_database() {
            // A login is then the same for all instances, and survives a restart.
            project.add_library_feature("scafra-session", "database")?;
        }
    }
    if part == Part::Flags && project.has_database() {
        // Every instance then sees a change.
        project.add_library_feature("scafra-flags", "database")?;
    }
    if part == Part::Ai && project.has_database() {
        project.add_library_feature("scafra-ai", "documents")?;
    }
    if matches!(
        part,
        Part::Messaging | Part::Kafka | Part::Nats | Part::Rabbitmq
    ) {
        project.add_library("scafra-messaging")?;
        if project.has_database() {
            // A message is then saved with what it is about.
            project.add_library_feature("scafra-messaging", "outbox")?;
        }
    }
    if part == Part::Seaorm {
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
    if part == Part::Graphql {
        // Its macros write the name of the crate.
        project.add_dependency("async-graphql", "7.2", &[]);
    }
    if part == Part::Notifications {
        // Mail, webhooks and live messages.
        for library in ["scafra-mail", "scafra-client", "scafra-channels"] {
            project.add_library(library)?;
        }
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
    // `scafra_build` for build.rs, which is written only when there is none.
    if part.needs_build_script() && !project.root().join("build.rs").exists() {
        project.add_build_support()?;
    }
    Ok(notes)
}

/// Migrations are part of the program, so a new one must start a new build.
/// `change_manifest` has made `scafra_build` usable.
fn add_build_script(project: &Project) -> Result<()> {
    let path = project.root().join("build.rs");
    if path.exists() {
        return Ok(());
    }
    fs::write(&path, include_str!("../templates/crud/build.rs.txt"))
        .with_context(|| format!("could not write {}", path.display()))?;
    println!("build.rs: a new migration starts a new build");
    Ok(())
}

/// A file with an example, and its module in `src/main.rs`.
struct Example {
    path: &'static str,
    text: &'static str,
    only_for_tests: bool,
}

/// The example of a part, where it goes in this project.
fn example(project: &Project, part: Part) -> Option<Example> {
    let (path, text) = part.recipe().example?;
    let only_for_tests = part == Part::Test;
    // src/tests.rs would be a second module `tests` when the crate has one in
    // src/main.rs or in a folder.
    let path = if only_for_tests && has_other_tests(project) {
        "src/not_found_test.rs"
    } else {
        path
    };
    Some(Example {
        path,
        text,
        only_for_tests,
    })
}

/// A module `tests` that is not src/tests.rs: written in src/main.rs, or the
/// folder src/tests.
fn has_other_tests(project: &Project) -> bool {
    if project.root().join("src/tests.rs").exists() {
        return false;
    }
    if project.root().join("src/tests").is_dir() {
        return true;
    }
    fs::read_to_string(project.root().join("src/main.rs")).is_ok_and(|text| {
        text.lines().any(|line| {
            let line = line.trim_start();
            line.strip_prefix("pub ")
                .unwrap_or(line)
                .strip_prefix("mod tests")
                .is_some_and(|rest| rest.trim_start().starts_with('{'))
        })
    })
}

/// `scafra-actuator` answers `GET /health`, and an application with two routes
/// for it does not start. `scafra new --kind service` wrote one: it goes when
/// it is as it was written, and otherwise the developer is told.
fn remove_generated_health_route(project: &Project) -> Result<()> {
    let path = project.root().join(HEALTH_CONTROLLER_PATH);
    if !path.is_file() {
        return Ok(());
    }
    let text =
        fs::read_to_string(&path).with_context(|| format!("could not read {}", path.display()))?;
    // Git on Windows may have given it other line ends.
    if text.replace("\r\n", "\n") == HEALTH_CONTROLLER {
        fs::remove_file(&path).with_context(|| format!("could not remove {}", path.display()))?;
        println!("{HEALTH_CONTROLLER_PATH}: removed, as `scafra-actuator` answers GET /health");
    } else if text.contains("\"/health\"") {
        println!(
            "{HEALTH_CONTROLLER_PATH}: remove its route GET /health, which `scafra-actuator` answers now; the application does not start with both. Or leave `health` out of `actuator.endpoints`."
        );
    }
    Ok(())
}

/// The parts that need a database come after one. Without a database, the
/// developer chooses one, or a script is told to.
pub(crate) fn with_database(
    has_database: bool,
    parts: &[Part],
    interactive: bool,
    input: &mut impl BufRead,
    output: &mut impl Write,
) -> Result<Vec<Part>> {
    // `scafra add admin sqlite` is the same as `scafra add sqlite admin`.
    let (mut chosen, others): (Vec<Part>, Vec<Part>) =
        parts.iter().partition(|part| part.is_database());
    let needs = others.iter().find(|part| part.needs_database());
    if let Some(needs) = needs.filter(|_| !has_database && chosen.is_empty()) {
        let name = needs.name();
        if !interactive {
            bail!(
                "`{name}` needs a database, and nothing was changed: run `scafra add sqlite {name}`, or postgres or mysql instead of sqlite"
            );
        }
        writeln!(output, "`{name}` needs a database.")?;
        let database = loop {
            let answer = crate::commands::ask("postgres, mysql or sqlite? ", input, output)?;
            match Part::from_str(&answer, true) {
                Ok(part) if part.is_database() => break part,
                _ => writeln!(output, "`{answer}` is not one of them.")?,
            }
        };
        chosen.push(database);
    }
    chosen.extend(others);
    Ok(chosen)
}

/// Writes the sections in the profiles `dev` and `test`, never in another.
/// The profile `dev` is chosen in the configuration as `scafra new --kind
/// crud` does, unless a profile is chosen there already.
fn add_development_settings(project: &Project, settings: &[(&str, &str)]) -> Result<()> {
    let configuration = project.configuration();
    let folder = configuration.parent().unwrap_or(project.root());
    for profile in ["dev", "test"] {
        let path = ["yaml", "yml"]
            .into_iter()
            .map(|extension| folder.join(format!("application-{profile}.{extension}")))
            .find(|path| path.is_file())
            .unwrap_or_else(|| folder.join(format!("application-{profile}.yaml")));
        add_settings(&path, settings)?;
    }
    let text = if configuration.is_file() {
        fs::read_to_string(&configuration)
            .with_context(|| format!("could not read {}", configuration.display()))?
    } else {
        String::new()
    };
    let chooses_profile = has_section(&text, "scafra.profiles")
        || text
            .lines()
            .any(|line| line.trim_start().starts_with("profiles:"));
    if chooses_profile {
        return Ok(());
    }
    if has_section(&text, "scafra") {
        println!(
            "{}: choose the profile `dev` while you develop, with `scafra.profiles.active: dev` or SCAFRA_PROFILE=dev",
            configuration.display()
        );
        return Ok(());
    }
    add_settings(&configuration, PROFILES)
}

const PROFILES: &[(&str, &str)] = &[(
    "scafra",
    "scafra:\n  profiles:\n    active: dev # production: SCAFRA_PROFILE=production\n",
)];

/// Adds the sections that are missing. What the developer wrote stays.
fn add_settings(path: &Path, settings: &[(&str, &str)]) -> Result<()> {
    if settings.is_empty() {
        return Ok(());
    }
    let mut text = if path.is_file() {
        fs::read_to_string(path).with_context(|| format!("could not read {}", path.display()))?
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
    fs::write(path, text).with_context(|| format!("could not write {}", path.display()))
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

fn add_example(project: &Project, example: &Example) -> Result<()> {
    let file = project.root().join(example.path);
    if file.exists() {
        println!("{}: was there already, and is not changed", example.path);
        return Ok(());
    }
    fs::write(&file, example.text)
        .with_context(|| format!("could not write {}", file.display()))?;
    let module = file
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    project.add_module(module, example.only_for_tests)?;
    println!("{}: an example", example.path);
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

    fn choose(
        has_database: bool,
        parts: &[Part],
        interactive: bool,
        answers: &str,
    ) -> (Result<Vec<Part>>, String) {
        let mut output = Vec::new();
        let chosen = with_database(
            has_database,
            parts,
            interactive,
            &mut answers.as_bytes(),
            &mut output,
        );
        (chosen, String::from_utf8(output).unwrap())
    }

    #[test]
    fn a_part_with_tables_needs_a_database() {
        for part in [
            Part::Admin,
            Part::Batch,
            Part::ApiKeys,
            Part::Passkeys,
            Part::Seaorm,
            Part::Notifications,
        ] {
            let (chosen, _) = choose(false, &[Part::Openapi, part], false, "");
            let error = chosen.unwrap_err().to_string();
            assert!(
                error.contains("needs a database") && error.contains("scafra add sqlite"),
                "{error}"
            );
            let (chosen, output) = choose(false, &[part], true, "oracle\nmysql\n");
            assert_eq!(chosen.unwrap(), [Part::Mysql, part]);
            assert!(output.contains("`oracle` is not one of them"), "{output}");
            assert_eq!(choose(true, &[part], false, "").0.unwrap(), [part]);
        }
        // The database is added first, wherever it is named.
        assert_eq!(
            choose(false, &[Part::Admin, Part::Sqlite], false, "")
                .0
                .unwrap(),
            [Part::Sqlite, Part::Admin]
        );
        assert_eq!(
            choose(false, &[Part::Mail], false, "").0.unwrap(),
            [Part::Mail]
        );
    }

    /// The CI that `scafra add github-actions` writes runs `cargo fmt --check`.
    #[test]
    fn the_examples_are_formatted() {
        use std::process::{Command, Stdio};
        for part in Part::value_variants() {
            let Some((path, text)) = part.recipe().example else {
                continue;
            };
            // `--check` succeeds with stdin even when it shows a change.
            let mut rustfmt = Command::new("rustfmt")
                .args(["--edition", "2021"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .expect("rustfmt starts");
            rustfmt
                .stdin
                .take()
                .unwrap()
                .write_all(text.as_bytes())
                .unwrap();
            let output = rustfmt.wait_with_output().unwrap();
            assert!(output.status.success(), "rustfmt failed for {path}");
            assert_eq!(
                String::from_utf8_lossy(&output.stdout),
                text,
                "{path} of `scafra add {}` is not formatted",
                part.name()
            );
        }
    }

    #[test]
    fn a_section_is_found_at_the_start_of_a_line_only() {
        assert!(has_section("server:\n  port: 1\ndata:\n", "data"));
        assert!(has_section("data.url: x\n", "data"));
        assert!(!has_section("reports:\n  data: 1\ndatabase: 2\n", "data"));
    }
}
