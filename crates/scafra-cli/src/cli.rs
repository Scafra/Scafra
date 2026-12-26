use clap::{Parser, Subcommand, ValueEnum};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
pub(crate) enum ApplicationKind {
    Web,
    Api,
    #[value(alias = "microservice")]
    Service,
    Monolith,
    /// An API with PostgreSQL, security, validation, tests and API documentation.
    Crud,
    /// Pages with registration, login, a second factor, mail and forms.
    Fullstack,
    /// A program that works in the background, without a web server.
    Worker,
    /// A command line tool.
    Cli,
    /// A library that connects applications to a service.
    Extension,
}

impl ApplicationKind {
    pub(crate) const ALL: [Self; 9] = [
        Self::Crud,
        Self::Fullstack,
        Self::Api,
        Self::Web,
        Self::Service,
        Self::Monolith,
        Self::Worker,
        Self::Cli,
        Self::Extension,
    ];

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Web => "web",
            Self::Api => "api",
            Self::Service => "service",
            Self::Monolith => "monolith",
            Self::Crud => "crud",
            Self::Fullstack => "fullstack",
            Self::Worker => "worker",
            Self::Cli => "cli",
            Self::Extension => "extension",
        }
    }

    pub(crate) fn description(self) -> &'static str {
        match self {
            Self::Web => "a web application with a plain-text greeting route",
            Self::Api => "a JSON API with a structured greeting response",
            Self::Service => "a service with a local health sample route",
            Self::Monolith => "a modular monolith with a bounded catalog module",
            Self::Crud => {
                "an API with PostgreSQL, security, validation, tests and API documentation"
            }
            Self::Fullstack => "pages with registration, login, a second factor, mail and forms",
            Self::Worker => "a program that works in the background, without a web server",
            Self::Cli => "a command line tool",
            Self::Extension => "a library that connects applications to a service",
        }
    }

    pub(crate) fn route(self) -> &'static str {
        match self {
            Self::Web => "/hello/Alice",
            Self::Api => "/api/greetings/Alice",
            Self::Service => "/health",
            Self::Monolith => "/catalog/items",
            Self::Crud => "/tasks",
            Self::Fullstack => "/login",
            Self::Worker | Self::Cli | Self::Extension => "",
        }
    }

    pub(crate) fn needs_serde(self) -> bool {
        matches!(self, Self::Api | Self::Monolith | Self::Crud)
    }

    pub(crate) fn sample_response(self) -> &'static str {
        match self {
            Self::Web => "Hello, Alice!",
            Self::Api => r#"{"message":"Hello, Alice!"}"#,
            Self::Service => "ok",
            Self::Monolith => r#"[{"id":1,"name":"Notebook"},{"id":2,"name":"Pen"}]"#,
            Self::Crud => r#"{"items":[],"page":0,"size":20,"hasNext":false}"#,
            Self::Fullstack | Self::Worker | Self::Cli | Self::Extension => "",
        }
    }

    pub(crate) fn response_format(self) -> &'static str {
        if self.needs_serde() {
            "json"
        } else {
            "text"
        }
    }
}

/// Optional capabilities added to the always-enabled HTTP starter.
#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
pub(crate) enum Capability {
    Web,
    Security,
    Jwt,
    Jwks,
    Actuator,
    Scheduler,
    Bootui,
    Openapi,
    Postgres,
    Mysql,
    Sqlite,
    Standard,
    StarterApi,
}

impl Capability {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Web => "web",
            Self::Security => "security",
            Self::Jwt => "jwt",
            Self::Jwks => "jwks",
            Self::Actuator => "actuator",
            Self::Scheduler => "scheduler",
            Self::Bootui => "bootui",
            Self::Openapi => "openapi",
            Self::Postgres => "postgres",
            Self::Mysql => "mysql",
            Self::Sqlite => "sqlite",
            Self::Standard => "standard",
            Self::StarterApi => "starter-api",
        }
    }
}

#[derive(Debug, Parser)]
#[command(
    name = "scafra",
    version,
    about = "Developer tooling for Scafra applications"
)]
pub(crate) struct Cli {
    #[command(subcommand)]
    pub(crate) command: CommandKind,
}

#[derive(Debug, Subcommand)]
pub(crate) enum CommandKind {
    /// Create a compilable Scafra application.
    ///
    /// Asks for what is missing when it runs in a terminal.
    New {
        name: Option<PathBuf>,
        /// Select the application shape; `web` when nothing asks for it.
        #[arg(long, value_enum)]
        kind: Option<ApplicationKind>,
        /// Add optional framework capabilities; HTTP is always included.
        #[arg(long, value_enum, value_delimiter = ',')]
        features: Vec<Capability>,
        /// Write the checks that run for each push.
        #[arg(long, value_enum, default_value = "github")]
        ci: crate::ci::Ci,
        /// Pages in React or Vue beside the API of `--kind crud`, with types
        /// from its description.
        #[arg(long, value_enum)]
        frontend: Option<crate::frontend::Frontend>,
    },
    /// Run the current application through Cargo.
    Dev {
        /// Select an exact configuration directory for the application.
        #[arg(long, value_name = "DIR", conflicts_with = "config_file")]
        config_dir: Option<PathBuf>,
        /// Select one required YAML, YML, or properties configuration file.
        #[arg(long, value_name = "FILE", conflicts_with = "config_dir")]
        config_file: Option<PathBuf>,
        /// Watch interval in milliseconds (100..=60000); defaults to 500.
        /// Overrides SCAFRA_DEV_POLL_INTERVAL_MS.
        #[arg(long, value_name = "MILLISECONDS", allow_hyphen_values = true)]
        poll_interval_ms: Option<String>,
        /// An experiment: put new code into the running application. Needs `dx`
        /// 0.7 and the feature `hotpatch` of `scafra`.
        #[arg(long, conflicts_with = "poll_interval_ms")]
        hot: bool,
    },
    /// Run the tests.
    Test {
        /// Wait for changes, and run only the tests that they affect.
        #[arg(long, short)]
        watch: bool,
        /// Watch interval in milliseconds (100..=60000); defaults to 500.
        #[arg(long, value_name = "MILLISECONDS", requires = "watch")]
        poll_interval_ms: Option<String>,
        /// Part of the name of a test, and options for `cargo test`.
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        arguments: Vec<String>,
    },
    /// Check the current application through Cargo.
    Check,
    /// Add a part of Scafra to the current application: the dependency,
    /// its settings and an example.
    Add {
        #[arg(value_enum, required = true)]
        parts: Vec<crate::add::Part>,
    },
    /// Move the application to the version of this command.
    ///
    /// Makes the changes that need no thought, and lists the others.
    Upgrade {
        /// Show the changes only.
        #[arg(long)]
        dry_run: bool,
    },
    /// List what `scafra add` can add.
    Catalog {
        /// As a page for the documentation.
        #[arg(long)]
        markdown: bool,
    },
    /// Write code for the current application.
    #[command(visible_alias = "g")]
    Generate {
        #[command(subcommand)]
        what: Generate,
    },
    /// Explain an error code, a component, or one side of the application.
    ///
    /// `scafra explain SCF0101`, `scafra explain OrderService`,
    /// `scafra explain graph`, `conditions`, `config`, `modules`, `security` or
    /// `startup`, which starts every component and shows how long each took.
    Explain {
        #[arg(default_value = "graph")]
        what: String,
        #[arg(long)]
        bin: Option<String>,
        /// Print JSON for other programs.
        #[arg(long)]
        json: bool,
        /// With `security`: fail when a route is open to everyone, for CI.
        #[arg(long)]
        fail_on_open: bool,
        /// A route that may be open, such as `GET /products/{id}` or `/login`.
        #[arg(long, value_name = "ROUTE", requires = "fail_on_open")]
        allow: Vec<String>,
    },
    /// Work with the settings of the application.
    Config {
        #[command(subcommand)]
        what: ConfigCommand,
    },
    /// Work with the description of the API.
    Openapi {
        #[command(subcommand)]
        what: OpenapiCommand,
    },
    /// Work with the description of the messages.
    Asyncapi {
        #[command(subcommand)]
        what: AsyncapiCommand,
    },
    /// Migrations, test data and reset of the database.
    Db {
        #[command(subcommand)]
        what: DbCommand,
    },
    /// Containers that Scafra started for development.
    Services {
        /// Stop them and delete their data.
        #[arg(long)]
        stop: bool,
        #[arg(long, conflicts_with = "stop")]
        json: bool,
    },
    /// Build a small container image. It has no shell, and does not run as root.
    Package {
        /// The name of the image; the name and version of the application
        /// otherwise.
        #[arg(long, short)]
        tag: Option<String>,
        /// The program, when the package has more than one.
        #[arg(long)]
        bin: Option<String>,
        /// Use a program for Linux that is built already.
        #[arg(long, value_name = "FILE")]
        binary: Option<PathBuf>,
        /// Build with another image, for example one with the certificates of
        /// your company.
        #[arg(long, value_name = "IMAGE")]
        rust_image: Option<String>,
        /// Write a Dockerfile to the project, and build nothing.
        #[arg(long, conflicts_with = "binary")]
        write: bool,
        /// More options for `docker build`, after `--`.
        #[arg(last = true)]
        arguments: Vec<String>,
    },
    /// Write a file for Kubernetes that fits the configuration for production.
    ///
    /// It has the probes, the time to stop, the migrations, limits and an
    /// account without rights. Secrets are named in it and not written.
    Kubernetes {
        /// Where the cluster gets the image; the name and version of the
        /// application otherwise.
        #[arg(long)]
        image: Option<String>,
        #[arg(long, short, default_value = "kubernetes.yaml")]
        output: PathBuf,
        #[arg(long, default_value_t = 2)]
        replicas: u32,
        #[arg(long)]
        namespace: Option<String>,
        /// Replace a file that exists.
        #[arg(long)]
        force: bool,
    },
    /// Check the tools and the project, and say how to fix what is wrong.
    Doctor {
        #[arg(long)]
        json: bool,
    },
    /// Show the code that `#[scafra::main]` writes for the current application.
    Expand {
        /// The program to show, when the package has more than one.
        #[arg(long)]
        bin: Option<String>,
        /// Print JSON for other programs.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum Generate {
    /// A table with a repository, routes, a migration and tests.
    ///
    /// `scafra generate resource product name:string price:i64 note:text?`
    Resource {
        name: String,
        /// `name:type`, where the type is string, text, i32, i64, f64, bool,
        /// uuid, date or datetime. `?` makes it optional.
        fields: Vec<String>,
        /// Pages with a list and a form instead of an API with JSON.
        #[arg(long)]
        html: bool,
    },
    /// A service with a constructor and a test.
    Service { name: String },
    /// A repository for a table that exists.
    Repository { name: String, fields: Vec<String> },
    /// Work that is repeated in the background.
    Job { name: String },
    /// An empty SQL file with the next number.
    Migration { name: String },
    /// Routes and types from the OpenAPI document of another system.
    ///
    /// The routes answer `501` until you write them. With `scafra-proxy` in
    /// front of the old system, delete those that are not written yet.
    FromOpenapi {
        /// JSON or YAML.
        file: PathBuf,
        /// The name of the new file.
        #[arg(long, default_value = "api")]
        name: String,
    },
    /// A test of the application.
    Test { name: String },
}

#[derive(Debug, Subcommand)]
pub(crate) enum ConfigCommand {
    /// Write a JSON Schema, so an editor knows the settings.
    Schema {
        #[arg(long, default_value = "scafra.schema.json")]
        output: PathBuf,
        #[arg(long)]
        bin: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum OpenapiCommand {
    /// Write the OpenAPI document without starting the server.
    Export {
        /// `-` prints it.
        #[arg(long, default_value = "openapi.json")]
        output: PathBuf,
        #[arg(long)]
        bin: Option<String>,
    },
    /// Write a client for TypeScript or Rust.
    Client {
        #[arg(long, short, value_enum, default_value = "typescript")]
        language: crate::api::Language,
        /// The document of another application. Without it, this one is asked.
        #[arg(long)]
        from: Option<PathBuf>,
        /// The name of the client in Rust, and of its settings.
        #[arg(long, default_value = "api")]
        name: String,
        /// `api.ts` otherwise, and a new file in this application for Rust.
        #[arg(long, short)]
        output: Option<PathBuf>,
        #[arg(long)]
        bin: Option<String>,
    },
    /// Fail when a change breaks programs that use the API, for CI.
    ///
    /// `scafra openapi diff openapi.json` compares a file with the application,
    /// and a second file takes the place of the application.
    Diff {
        /// The description that the programs use.
        before: PathBuf,
        after: Option<PathBuf>,
        #[arg(long)]
        bin: Option<String>,
        /// Print JSON for other programs.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum AsyncapiCommand {
    /// Write an AsyncAPI document with every topic, without starting the
    /// application.
    Export {
        /// `-` prints it.
        #[arg(long, default_value = "asyncapi.json")]
        output: PathBuf,
        #[arg(long)]
        bin: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum DbCommand {
    /// Run the migrations that are missing.
    Migrate,
    /// Show which migrations have run.
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Write entities and repositories for the tables that the database has.
    ///
    /// The database is only read. Files that exist are kept.
    Import {
        /// Every table otherwise.
        tables: Vec<String>,
        #[arg(long)]
        bin: Option<String>,
    },
    /// Delete everything and run the migrations again. Not for production.
    Reset {
        /// Needed for a database on another machine.
        #[arg(long)]
        force: bool,
        /// Run the functions with `#[seed]` afterwards.
        #[arg(long)]
        seed: bool,
    },
    /// Run the functions with `#[seed]`.
    Seed {
        /// Needed in a profile for production.
        #[arg(long)]
        force: bool,
    },
}

pub(crate) fn parse() -> Cli {
    Cli::parse()
}
