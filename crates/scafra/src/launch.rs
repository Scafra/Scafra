//! The entry points called by `#[scafra::main]`.

use std::{
    future::Future,
    process::exit,
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

use scafra_config::{ConfigError, ConfigLoader};
use scafra_core::{AsyncResourceSet, BoxError, LifecycleHooks};
use scafra_foundation::{ShutdownPolicy, ShutdownReason};

use crate::program::Program;
use crate::{
    __private::{log_cleanup_failure, log_startup_failure, GraphContext},
    context::MigrationFiles,
    dev_reload::run_dev_supervisor,
    StartupError,
};

/// When everything has to be finished. All parts of a shutdown share it.
#[derive(Clone)]
pub(crate) struct Deadline {
    policy: ShutdownPolicy,
    end: Arc<OnceLock<Instant>>,
    /// Ends the process when code that never yields holds it back.
    owns_process: bool,
}

impl Deadline {
    pub(crate) fn new(policy: ShutdownPolicy, owns_process: bool) -> Self {
        Self {
            policy,
            end: Arc::default(),
            owns_process,
        }
    }

    /// Leaves a moment to end the process in an orderly way.
    fn usable(&self) -> Duration {
        let grace = self.policy.grace_period();
        grace.saturating_sub((grace / 10).min(Duration::from_secs(1)))
    }

    /// Starts the clock. Later calls change nothing.
    pub(crate) fn begin(&self) {
        let _ = self.end.get_or_init(|| {
            if self.owns_process && self.policy.force_after_grace() {
                let grace = self.policy.grace_period();
                std::thread::spawn(move || {
                    std::thread::sleep(grace);
                    eprintln!("Scafra stopped the process: shutdown took longer than `shutdown.grace_period_seconds`");
                    exit(1);
                });
            }
            Instant::now() + self.usable()
        });
    }

    fn remaining(&self) -> Duration {
        self.end.get().map_or_else(
            || self.usable(),
            |end| end.saturating_duration_since(Instant::now()),
        )
    }

    /// What resources may use of the time that is left.
    pub(crate) fn policy(&self) -> ShutdownPolicy {
        ShutdownPolicy::new(self.remaining(), self.policy.force_after_grace())
    }

    /// Requests may use most of the time, but not what is needed to close
    /// resources afterwards.
    #[cfg(feature = "web")]
    pub(crate) fn drain_policy(&self, delay: Duration) -> ShutdownPolicy {
        let usable = self.usable().saturating_sub(delay);
        let reserved = (usable / 5).min(Duration::from_secs(5));
        ShutdownPolicy::new(
            usable.saturating_sub(reserved),
            self.policy.force_after_grace(),
        )
    }

    /// Runs the last steps, but not longer than allowed.
    pub(crate) async fn limit<T>(
        &self,
        work: impl Future<Output = Result<T, StartupError>>,
    ) -> Result<T, StartupError> {
        self.begin();
        if !self.policy.force_after_grace() {
            return work.await;
        }
        tokio::time::timeout(self.remaining(), work)
            .await
            .unwrap_or(Err(StartupError::ShutdownDeadline))
    }
}

pub(crate) fn hook_failure(name: &'static str, error: BoxError) -> StartupError {
    scafra_foundation::error!(hook = name, %error, "a lifecycle function failed");
    StartupError::Hook { name }
}

/// Runs the functions in order and stops at the first error.
pub(crate) async fn run_hooks(
    hooks: Vec<(&'static str, scafra_core::HookFuture)>,
) -> Result<(), StartupError> {
    for (name, hook) in hooks {
        hook.await.map_err(|error| hook_failure(name, error))?;
    }
    Ok(())
}

/// Runs every function, also when one fails.
pub(crate) async fn run_shutdown_hooks(
    hooks: Vec<(&'static str, scafra_core::HookFuture)>,
) -> Result<(), StartupError> {
    let mut result = Ok(());
    for (name, hook) in hooks {
        if let Err(error) = hook.await {
            result = Err(hook_failure(name, error));
        }
    }
    result
}

/// Stops when the process that watches the source files is gone. A killed
/// supervisor would otherwise leave an application behind that holds the port.
#[cfg(all(unix, debug_assertions))]
fn follow_parent() {
    let parent = std::os::unix::process::parent_id();
    std::thread::spawn(move || {
        while std::os::unix::process::parent_id() == parent {
            std::thread::sleep(Duration::from_millis(500));
        }
        exit(0);
    });
}

/// `cargo run` watches the source files in debug builds.
fn supervise(manifest_dir: &str) {
    #[cfg(all(unix, debug_assertions))]
    if std::env::var_os("SCAFRA_DEV_CHILD").is_some() {
        follow_parent();
    }
    // A question for help is answered once and is not watched. It is the
    // first argument that is not a setting, as where it is answered.
    let asks_for_help = std::env::args()
        .skip(1)
        .find(|argument| !(argument.contains('.') && argument.contains('=')))
        .is_some_and(|argument| is_help(&argument));
    if cfg!(debug_assertions)
        && std::env::var_os("SCAFRA_DEV_CHILD").is_none()
        && std::env::var("SCAFRA_DEV_RELOAD").as_deref() != Ok("false")
        && !asks_for_help
        && std::env::args()
            .skip(1)
            .all(|argument| argument.starts_with("--"))
    {
        exit(match std::env::current_exe() {
            Ok(executable) => run_dev_supervisor(manifest_dir, executable),
            Err(error) => {
                eprintln!("Scafra could not locate the application binary: {error}");
                1
            }
        });
    }
}

fn runtime() -> tokio::runtime::Runtime {
    match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("Scafra could not create the Tokio runtime: {error}");
            exit(1);
        }
    }
}

static ARGUMENTS: OnceLock<Vec<String>> = OnceLock::new();

/// The command line without the settings, such as `--server.port=9000`. The
/// first entry is the name of the program, as argument parsers expect.
pub fn arguments() -> &'static [String] {
    ARGUMENTS.get_or_init(|| std::env::args().collect())
}

/// Adds settings from the command line and keeps the other arguments.
fn read_arguments(loader: ConfigLoader) -> ConfigLoader {
    let mut arguments = std::env::args();
    let program = arguments.next();
    let (loader, rest) = loader.arguments(arguments);
    let _ = ARGUMENTS.set(program.into_iter().chain(rest).collect());
    loader
}

/// Answers questions from the CLI about the program without starting it.
fn describe(program: &Program, context: &GraphContext) {
    if arguments().get(1).map(String::as_str) == Some("scafra:describe") {
        println!("{}", program.describe(context));
        exit(0);
    }
}

/// The words that a web program understands as its first argument. Without
/// one it starts the server.
#[cfg(any(test, feature = "web"))]
fn commands() -> Vec<&'static str> {
    let mut commands = Vec::new();
    if cfg!(feature = "data") {
        commands.push("migrate");
    }
    // For the `scafra` tool.
    commands.extend(["scafra:describe", "scafra:startup", "scafra:seed"]);
    if cfg!(feature = "data") {
        commands.extend([
            "scafra:migrate",
            "scafra:status",
            "scafra:tables",
            "scafra:reset",
        ]);
    }
    commands
}

/// The known command that `argument` looks like a misspelling of: at most two
/// letters apart, without regard to case, or the beginning or a longer form of
/// it, such as `migrat` or `migrates` for `migrate`.
#[cfg(any(test, feature = "web"))]
fn misspelled<'a>(argument: &str, commands: &[&'a str]) -> Option<&'a str> {
    let argument = argument.to_lowercase();
    commands
        .iter()
        .filter_map(|command| {
            let distance = edit_distance(&argument, command);
            let related = argument.chars().count() >= 3
                && (command.starts_with(argument.as_str()) || argument.starts_with(command));
            (distance <= 2 || related).then_some((distance, *command))
        })
        .min()
        .map(|(_, command)| command)
}

/// Insertions, removals and replacements of single characters.
#[cfg(any(test, feature = "web"))]
fn edit_distance(left: &str, right: &str) -> usize {
    let right = right.chars().collect::<Vec<_>>();
    let mut previous = (0..=right.len()).collect::<Vec<_>>();
    for (row, left) in left.chars().enumerate() {
        let mut current = vec![row + 1; right.len() + 1];
        for (column, right) in right.iter().enumerate() {
            let replace = previous[column] + usize::from(left != *right);
            current[column + 1] = replace
                .min(previous[column + 1] + 1)
                .min(current[column] + 1);
        }
        previous = current;
    }
    previous[right.len()]
}

/// `--help`, `-h` or `help`.
fn is_help(argument: &str) -> bool {
    matches!(argument, "--help" | "-h" | "help")
}

/// What `<program> --help` prints: the commands and how settings are written.
/// `arguments` are those after the name of the program, without settings.
/// A command followed by `--help` or `-h`, such as `migrate --help`, gets the
/// help too instead of being run. `None` when the arguments ask for something
/// else, or when `mode` is `none`, which leaves every argument, also
/// `--help`, to the application.
#[cfg(any(test, feature = "web"))]
fn help(
    arguments: &[String],
    program: &str,
    commands: &[&str],
    mode: scafra_config::UnknownCommands,
) -> Option<String> {
    let asks = match arguments {
        [first, ..] if is_help(first) => true,
        [command, rest @ ..] if commands.contains(&command.as_str()) => rest
            .iter()
            .any(|argument| matches!(argument.as_str(), "--help" | "-h")),
        _ => false,
    };
    if !asks || mode == scafra_config::UnknownCommands::None {
        return None;
    }
    let mut text = format!(
        "Usage: {program} [COMMAND] [--KEY=VALUE]...\n\nWithout a command it starts the server.\n"
    );
    let commands = commands
        .iter()
        .filter(|command| !command.starts_with("scafra:"))
        .collect::<Vec<_>>();
    if !commands.is_empty() {
        text.push_str("\nCommands:\n");
        for command in commands {
            let purpose = match *command {
                "migrate" => "Runs the database migrations and ends",
                _ => "",
            };
            text.push_str(&format!("  {command:<10}{purpose}\n"));
        }
    }
    text.push_str(
        "\nSettings, where each source wins over the ones below it:
  --server.port=9000          on the command line, a key with a dot and `=`
  SCAFRA_SERVER_PORT=9000     in the environment, with the prefix SCAFRA_ unless the program sets another
  scafra.import               in the places that the files import
  application-<profile>.yaml  in the files of the active profile, as in SCAFRA_PROFILE=prod
  application.yaml            in the files: also .yml, .toml and .properties",
    );
    Some(text)
}

/// Why `command` stops the program, or `None` when it is a command, an option
/// such as `--json`, or an argument that `mode` leaves to the application.
#[cfg(any(test, feature = "web"))]
fn unknown_command(
    command: &str,
    commands: &[&str],
    mode: scafra_config::UnknownCommands,
) -> Option<String> {
    use scafra_config::UnknownCommands;
    if command.starts_with('-') || commands.contains(&command) {
        return None;
    }
    let close = misspelled(command, commands);
    match mode {
        UnknownCommands::None => return None,
        UnknownCommands::Typos if close.is_none() => return None,
        _ => {}
    }
    let suggestion = close
        .map(|close| format!(" Did you mean `{close}`?"))
        .unwrap_or_default();
    let known = commands
        .iter()
        .filter(|command| !command.starts_with("scafra:"))
        .map(|command| format!("`{command}`"))
        .collect::<Vec<_>>();
    let known = if known.is_empty() {
        "It has no commands of its own.".to_owned()
    } else {
        format!("Its commands are {}.", known.join(", "))
    };
    Some(format!(
        "`{command}` is not a command of this program.{suggestion}\n{known} Without a command it starts the server. Settings are written like `--server.port=9000`. `startup.reject_unknown_commands: none` leaves every argument to the application."
    ))
}

/// Ends the process when the first argument looks like a misspelled command,
/// instead of starting the server: a misspelled command in a deployment would
/// otherwise leave a server running where a task was meant to end.
/// `startup.reject_unknown_commands` selects which arguments stop it
/// (`typos`, `all` or `none`). A configuration that cannot be read keeps the
/// default, and is reported after this.
///
/// `--help`, `-h` and `help`, also after a command such as `migrate`, print
/// the commands and how settings are written, and end the process with 0,
/// unless the mode is `none`.
#[cfg(feature = "web")]
fn reject_unknown_command(context: &GraphContext) {
    let Some(command) = arguments().get(1) else {
        return;
    };
    let mode = context
        .config()
        .map(|config| config.startup.reject_unknown_commands)
        .unwrap_or_default();
    let program = arguments()
        .first()
        .and_then(|path| std::path::Path::new(path).file_name())
        .map_or_else(
            || "<program>".to_owned(),
            |name| name.to_string_lossy().into_owned(),
        );
    if let Some(text) = help(&arguments()[1..], &program, &commands(), mode) {
        println!("{text}");
        exit(0);
    }
    if let Some(message) = unknown_command(command, &commands(), mode) {
        eprintln!("{message}");
        exit(2);
    }
}

/// `<application> migrate`. The providers of further databases run their
/// migrations when they are asked for.
pub(crate) fn asks_for_migrations() -> bool {
    cfg!(feature = "data")
        && match arguments().get(1).map(String::as_str) {
            Some("scafra:migrate") => true,
            // It may be a word of the tool itself.
            Some("migrate") => KIND.get() != Some(&Kind::Tool),
            _ => false,
        }
}

static KIND: OnceLock<Kind> = OnceLock::new();

/// A worker or cli program, which `launch_worker` runs.
pub(crate) fn runs_without_server() -> bool {
    KIND.get().is_some()
}

/// Closes the databases after the migrations and ends the process.
async fn finish_migrations<R: AsyncResourceSet>(resources: R, policy: ShutdownPolicy) {
    if let Err(error) = resources
        .shutdown(ShutdownReason::ApplicationRequest, policy)
        .await
    {
        eprintln!("The program did not close cleanly: {error}");
        exit(1);
    }
    println!("So are other databases, and the tables of libraries.");
    exit(0);
}

/// `scafra db seed` starts the program with this argument.
fn asks_for_seeds(context: &GraphContext) -> bool {
    if arguments().get(1).map(String::as_str) != Some("scafra:seed") {
        return false;
    }
    if is_production(context) && !arguments().iter().any(|argument| argument == "--force") {
        eprintln!("The profile is for production. Add `--force` to fill its database with data.");
        exit(1);
    }
    true
}

/// Whether the profile is called something like `prod` or `production-eu`.
pub(crate) fn is_production(context: &GraphContext) -> bool {
    context.profile().is_ok_and(|profile| {
        profile
            .split(',')
            .any(|name| name.trim().starts_with("prod"))
    })
}

/// `scafra explain startup` starts the program with this argument.
fn asks_for_times() -> bool {
    arguments().get(1).map(String::as_str) == Some("scafra:startup")
}

/// Prints how long each part took, closes the resources and ends the process.
async fn show_times<R: AsyncResourceSet>(
    context: &GraphContext,
    prepared: Duration,
    constructed: Duration,
    resources: R,
    policy: ShutdownPolicy,
) {
    let micros = |time: Duration| u64::try_from(time.as_micros()).unwrap_or(u64::MAX);
    let times = serde_json::json!({"startup": {
        "configuration": micros(prepared),
        "components": micros(constructed),
        "providers": crate::reports::startup(context),
    }});
    if let Err(error) = resources
        .shutdown(ShutdownReason::ApplicationRequest, policy)
        .await
    {
        eprintln!("The program did not close cleanly: {error}");
        exit(1);
    }
    println!("{times}");
    exit(0);
}

/// Runs the functions with `#[seed]` and ends the process.
async fn seed<R: AsyncResourceSet>(hooks: LifecycleHooks, resources: R, policy: ShutdownPolicy) {
    let count = hooks.seed.len();
    let result = run_hooks(hooks.seed).await;
    let closed = resources
        .shutdown(ShutdownReason::ApplicationRequest, policy)
        .await;
    if let Err(error) = &closed {
        eprintln!("The program did not close cleanly: {error}");
    }
    match result {
        Ok(()) if count == 0 => {
            eprintln!("There is no data to add. Mark a function with `#[seed]`.");
            exit(1);
        }
        Ok(()) => {
            println!("The database was filled by {count} function(s).");
            exit(0);
        }
        Err(StartupError::Hook { name }) => eprintln!("`{name}` failed. The log has the reason."),
        Err(error) => eprintln!("The database was not filled: {error}"),
    }
    exit(1);
}

/// Ends the process when the framework or a component has invalid settings,
/// after listing every problem.
fn check_configuration(context: &GraphContext, check: fn(&GraphContext) -> Vec<ConfigError>) {
    let unknown = context.loader().unknown_keys().unwrap_or_default();
    let framework = context.config().err().filter(|error| {
        // The list of unknown keys already has this one, with a suggestion.
        !matches!(error, ConfigError::InvalidValue { path, .. }
            if unknown.iter().any(|unknown| unknown.key.starts_with(path.as_str())))
    });
    let mut settings = check(context);
    settings.extend(crate::reload::settings(context).err());
    #[cfg(feature = "telemetry")]
    settings.extend(crate::telemetry::settings(context).err());
    let mut lines = unknown.iter().map(ToString::to_string).collect::<Vec<_>>();
    // A configuration that cannot be read keeps the safe defaults; its
    // problems are listed below.
    let startup = context
        .config()
        .map(|config| config.startup.clone())
        .unwrap_or_default();
    let profiles =
        crate::safety::check_profiles(context.loader(), &startup, !cfg!(debug_assertions));
    for warning in &profiles.warnings {
        eprintln!("Scafra warning: {warning}");
    }
    lines.extend(profiles.problems);
    if let (true, Ok(config)) = (is_production(context), context.config()) {
        lines.extend(crate::safety::production_problems(config));
        #[cfg(feature = "devui")]
        lines.extend(crate::devui::problem(context));
    }
    if lines.is_empty() && framework.is_none() && settings.is_empty() {
        #[cfg(feature = "data")]
        if let Ok(config) = context.config() {
            scafra_data::__private::log_error_detail(config.data.logs_error_detail());
        }
        return;
    }
    for error in framework.into_iter().chain(settings) {
        for line in error.report() {
            if !lines.contains(&line) {
                lines.push(line);
            }
        }
    }
    eprintln!("The configuration has {} problem(s):", lines.len());
    for line in lines {
        eprintln!("  - {line}");
    }
    eprintln!("`scafra explain SCF0501` tells more");
    exit(1);
}

/// `<application> migrate`, and what `scafra db` asks the program to do. Each
/// ends the process.
#[allow(unused_variables)]
async fn migrate(context: &GraphContext, files: MigrationFiles) {
    #[cfg(feature = "data")]
    crate::commands::run(context, files).await;
}

/// Runs the application between the start and the end of its log.
pub(crate) async fn with_log<F>(context: &GraphContext, work: F) -> Result<(), StartupError>
where
    F: Future<Output = Result<(), StartupError>>,
{
    // It connects when `dx serve` has started this process, and no other time.
    #[cfg(all(debug_assertions, feature = "hotpatch"))]
    dioxus_devtools::connect_subsecond();
    #[cfg(feature = "telemetry")]
    {
        let telemetry = crate::telemetry::start(context)?;
        let _watch = crate::reload::watch(context)?;
        let result = work.await;
        if let Some(telemetry) = telemetry {
            telemetry.stop(crate::telemetry::PATIENCE).await;
        }
        result
    }
    #[cfg(not(feature = "telemetry"))]
    {
        scafra_foundation::init_runtime_logging(&context.config()?.logging);
        let _watch = crate::reload::watch(context)?;
        work.await
    }
}

fn finish(runtime: tokio::runtime::Runtime, result: Result<(), StartupError>) {
    // Blocking work that ignores the shutdown must not keep the process.
    runtime.shutdown_timeout(Duration::from_millis(500));
    if let Err(error) = result {
        log_startup_failure(&error);
        exit(1);
    }
}

/// Runs a web application until it is asked to stop.
#[cfg(feature = "web")]
pub fn launch<L, B, F, R>(program: &'static Program, prepare: L, boot: B)
where
    L: Future<Output = ConfigLoader>,
    B: FnOnce(GraphContext) -> F,
    F: Future<Output = Result<crate::__private::Booted<R>, StartupError>>,
    R: AsyncResourceSet,
{
    supervise(program.manifest_dir);
    let runtime = runtime();
    let result = runtime.block_on(async {
        let started = Instant::now();
        let context = GraphContext::new(read_arguments(prepare.await));
        reject_unknown_command(&context);
        context.set_program(program);
        describe(program, &context);
        check_configuration(&context, program.check);
        migrate(&context, program.migrations).await;
        // It grows with the application, and would be part of all that follows.
        let application = Box::pin(boot(context.clone()));
        if asks_for_migrations() {
            let booted = application.await?;
            finish_migrations(booted.resources, context.config()?.shutdown.policy()).await;
            return Ok(());
        }
        if asks_for_times() {
            let config = context.config()?;
            scafra_foundation::init_tool_logging(&config.logging);
            let (prepared, constructing) = (started.elapsed(), Instant::now());
            let resources = application.await?.resources;
            let (constructed, policy) = (constructing.elapsed(), config.shutdown.policy());
            show_times(&context, prepared, constructed, resources, policy).await;
            return Ok(());
        }
        if asks_for_seeds(&context) {
            let config = context.config()?;
            scafra_foundation::init_runtime_logging(&config.logging);
            let booted = application.await?;
            seed(booted.hooks, booted.resources, config.shutdown.policy()).await;
            return Ok(());
        }
        let conditions = context.clone();
        crate::startup::run_application(&context, true, |_| async move {
            program.log_conditions(&conditions);
            let booted = application.await?;
            Ok(crate::startup::Assembly {
                router: Some(crate::web::ApplicationRouter::Finalized(booted.router)),
                hooks: booted.hooks,
                resources: booted.resources,
            })
        })
        .await
    });
    finish(runtime, result);
}

/// What a program without a web server is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Kind {
    /// It works in the background.
    Worker,
    /// A person runs it and reads what it prints. The log goes to the standard
    /// error, from the level `warn` unless the configuration says something
    /// else, and the program is not restarted when a file changes.
    Tool,
}

/// Runs a program without a web server. It ends when `work` does, or when the
/// process is asked to stop. `work` is then dropped at its next `await`.
pub fn launch_worker<L, B, F, A, R, W, D>(
    program: &'static Program,
    kind: Kind,
    prepare: L,
    boot: B,
    work: W,
) where
    L: Future<Output = ConfigLoader>,
    B: FnOnce(GraphContext) -> F,
    F: Future<Output = Result<(A, LifecycleHooks, R), StartupError>>,
    R: AsyncResourceSet,
    W: FnOnce(A) -> D,
    D: Future<Output = Result<(), BoxError>>,
{
    let _ = KIND.set(kind);
    if kind == Kind::Worker {
        supervise(program.manifest_dir);
    }
    let runtime = runtime();
    let result = runtime.block_on(async {
        let started = Instant::now();
        let context = GraphContext::new(read_arguments(prepare.await));
        context.set_program(program);
        describe(program, &context);
        check_configuration(&context, program.check);
        migrate(&context, program.migrations).await;
        if asks_for_times() {
            let config = context.config()?;
            scafra_foundation::init_tool_logging(&config.logging);
            let (prepared, constructing) = (started.elapsed(), Instant::now());
            let (_, _, resources) = Box::pin(boot(context.clone())).await?;
            let (constructed, policy) = (constructing.elapsed(), config.shutdown.policy());
            show_times(&context, prepared, constructed, resources, policy).await;
            return Ok(());
        }
        if kind == Kind::Tool {
            let mut logging = context.config()?.logging.clone();
            if context.loader().lookup("logging.level")?.is_none() {
                logging.level = scafra_foundation::LogLevel::Warn;
            }
            scafra_foundation::init_tool_logging(&logging);
            return run_worker(program, kind, &context, boot, work).await;
        }
        let working = run_worker(program, kind, &context, boot, work);
        with_log(&context, working).await
    });
    if kind == Kind::Tool && matches!(result, Err(StartupError::Hook { name: "main" })) {
        // The person has read the reason.
        runtime.shutdown_timeout(Duration::from_millis(500));
        exit(1);
    }
    finish(runtime, result);
}

async fn run_worker<B, F, A, R, W, D>(
    program: &'static Program,
    kind: Kind,
    context: &GraphContext,
    boot: B,
    work: W,
) -> Result<(), StartupError>
where
    B: FnOnce(GraphContext) -> F,
    F: Future<Output = Result<(A, LifecycleHooks, R), StartupError>>,
    R: AsyncResourceSet,
    W: FnOnce(A) -> D,
    D: Future<Output = Result<(), BoxError>>,
{
    let config = context.config()?;
    program.log_conditions(context);
    let deadline = Deadline::new(config.shutdown.policy(), true);
    let (arguments, hooks, resources) = Box::pin(boot(context.clone())).await?;
    if asks_for_migrations() {
        finish_migrations(resources, config.shutdown.policy()).await;
        return Ok(());
    }
    if asks_for_seeds(context) {
        seed(hooks, resources, config.shutdown.policy()).await;
        return Ok(());
    }
    let work = async {
        run_hooks(hooks.start).await?;
        run_hooks(hooks.ready).await?;
        work(arguments).await.map_err(|error| match kind {
            Kind::Worker => hook_failure("main", error),
            Kind::Tool => {
                eprintln!("error: {error}");
                StartupError::Hook { name: "main" }
            }
        })
    };
    let (result, reason) = tokio::select! {
        result = work => {
            let reason = match result {
                Ok(()) => ShutdownReason::ApplicationRequest,
                Err(_) => ShutdownReason::RuntimeFailure,
            };
            (result, reason)
        }
        () = stop_requested() => (Ok(()), ShutdownReason::Signal),
    };
    resources.request_shutdown(reason);
    let cleanup = deadline
        .limit(async {
            let hooks = run_shutdown_hooks(hooks.shutdown).await;
            resources.shutdown(reason, deadline.policy()).await?;
            hooks
        })
        .await;
    match (result, cleanup) {
        (Ok(()), cleanup) => cleanup,
        (Err(error), cleanup) => {
            if let Err(cleanup) = cleanup {
                log_cleanup_failure(&cleanup);
            }
            Err(error)
        }
    }
}

/// Ctrl-C, or SIGTERM from a container platform.
async fn stop_requested() {
    let interrupt = async {
        if tokio::signal::ctrl_c().await.is_err() {
            std::future::pending::<()>().await;
        }
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(_) => std::future::pending().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        () = interrupt => {}
        () = terminate => {}
    }
}

#[cfg(test)]
mod tests {
    use super::{commands, help, unknown_command};

    fn words(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| (*word).to_owned()).collect()
    }
    use scafra_config::UnknownCommands;

    #[test]
    fn by_default_a_misspelled_command_stops_with_the_right_one() {
        let commands = ["migrate", "scafra:describe", "scafra:migrate"];
        for typo in [
            "migrere", "migrat", "Migrate", "MIGRATE", "migrates", "mgirate",
        ] {
            let message = unknown_command(typo, &commands, UnknownCommands::default()).expect(typo);
            assert!(
                message.contains(&format!("`{typo}` is not a command")),
                "{message}"
            );
            assert!(message.contains("Did you mean `migrate`?"), "{message}");
            assert!(message.contains("Its commands are `migrate`."), "{message}");
        }
        for known in ["migrate", "scafra:migrate", "--json", "-v"] {
            for mode in [UnknownCommands::Typos, UnknownCommands::All] {
                assert_eq!(unknown_command(known, &commands, mode), None, "{known}");
            }
        }
    }

    #[test]
    fn by_default_an_argument_that_is_not_close_to_a_command_still_starts() {
        let commands = ["migrate", "scafra:describe", "scafra:migrate"];
        for argument in ["import", "2026-11", "serve", "m", "mi", "report.csv"] {
            assert_eq!(
                unknown_command(argument, &commands, UnknownCommands::default()),
                None,
                "{argument}"
            );
        }
    }

    #[test]
    fn all_stops_every_unknown_argument_and_none_stops_nothing() {
        let commands = ["migrate", "scafra:describe"];
        let message = unknown_command("serve", &commands, UnknownCommands::All).expect("all");
        assert!(message.contains("`serve` is not a command"), "{message}");
        assert!(!message.contains("Did you mean"), "{message}");
        let message =
            unknown_command("serve", &["scafra:describe"], UnknownCommands::All).expect("all");
        assert!(message.contains("no commands of its own"), "{message}");
        for argument in ["migrere", "serve"] {
            assert_eq!(
                unknown_command(argument, &commands, UnknownCommands::None),
                None,
                "{argument}"
            );
        }
    }

    #[test]
    fn help_shows_the_commands_and_the_settings_unless_the_mode_is_none() {
        let commands = ["migrate", "scafra:describe", "scafra:migrate"];
        for argument in ["--help", "-h", "help"] {
            for mode in [UnknownCommands::Typos, UnknownCommands::All] {
                let text = help(&words(&[argument]), "shop", &commands, mode).expect(argument);
                assert!(text.starts_with("Usage: shop [COMMAND]"), "{text}");
                assert!(text.contains("starts the server"), "{text}");
                assert!(
                    text.contains("  migrate   Runs the database migrations"),
                    "{text}"
                );
                assert!(!text.contains("scafra:"), "{text}");
                assert!(text.contains("--server.port=9000"), "{text}");
                assert!(text.contains("SCAFRA_SERVER_PORT=9000"), "{text}");
                assert!(text.contains(".toml"), "{text}");
            }
            // The application reads its own arguments, and so its own help.
            assert_eq!(
                help(
                    &words(&[argument]),
                    "shop",
                    &commands,
                    UnknownCommands::None
                ),
                None
            );
        }
        let text = help(
            &words(&["--help"]),
            "shop",
            &["scafra:describe"],
            UnknownCommands::Typos,
        )
        .expect("help");
        assert!(!text.contains("Commands:"), "{text}");
        for argument in ["--helps", "helpme", "--json", "migrate", "Help"] {
            assert_eq!(
                help(
                    &words(&[argument]),
                    "shop",
                    &commands,
                    UnknownCommands::Typos
                ),
                None,
                "{argument}"
            );
        }
    }

    #[test]
    fn a_command_followed_by_help_shows_the_help_instead_of_running() {
        let commands = ["migrate", "scafra:describe", "scafra:migrate"];
        for arguments in [
            &["migrate", "--help"][..],
            &["migrate", "-h"],
            &["migrate", "--force", "--help"],
        ] {
            for mode in [UnknownCommands::Typos, UnknownCommands::All] {
                let text = help(&words(arguments), "shop", &commands, mode)
                    .unwrap_or_else(|| panic!("{arguments:?}"));
                assert!(
                    text.contains("  migrate   Runs the database migrations"),
                    "{text}"
                );
            }
            assert_eq!(
                help(&words(arguments), "shop", &commands, UnknownCommands::None),
                None,
                "{arguments:?}"
            );
        }
        // Only a command of the program, and only the options for help.
        for arguments in [
            &["import", "--help"][..],
            &["migrate", "help"],
            &["migrate"],
        ] {
            assert_eq!(
                help(&words(arguments), "shop", &commands, UnknownCommands::Typos),
                None,
                "{arguments:?}"
            );
        }
    }

    #[test]
    fn the_commands_of_the_scafra_tool_are_known() {
        let commands = commands();
        for command in ["scafra:describe", "scafra:startup", "scafra:seed"] {
            assert!(commands.contains(&command), "{command}");
        }
        assert_eq!(commands.contains(&"migrate"), cfg!(feature = "data"));
        assert_eq!(commands.contains(&"scafra:status"), cfg!(feature = "data"));
    }
}
