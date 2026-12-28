//! What the application tells about itself, for `/actuator` and the Dev UI.
//!
//! ```ignore
//! use scafra::reports::Report;
//!
//! extension.report(Report::new("search-index", "Search index", move || {
//!     let index = index.clone();
//!     async move { json!({"documents": index.len()}) }
//! }));
//! ```

pub use scafra_foundation::report::{Action, Input, Report, Value};
use serde_json::json;

use crate::{__private::GraphContext, program::Program};

/// Reports that every application has. Secrets are left out by the parts that
/// describe the program.
pub(crate) fn register(context: &GraphContext, program: &'static Program) {
    let runtime = context.runtime();
    let reloaded = context.downgrade();
    let describe = |read: fn(&'static Program, &GraphContext) -> Value| {
        // The context holds the runtime, which must not hold itself.
        let context = context.downgrade();
        move || {
            let value = context.upgrade().map(|context| read(program, &context));
            async move { value.unwrap_or_default() }
        }
    };
    runtime.add_report(Report::new(
        "components",
        "Components",
        describe(|program, context| program.graph(context)),
    ));
    runtime.add_report(Report::new(
        "conditions",
        "Conditions",
        describe(|program, context| program.conditions(context)),
    ));
    runtime.add_report(
        Report::new(
            "configuration",
            "Configuration",
            describe(|_, context| crate::program::configuration(context.loader())),
        )
        .action("reload", "Read again", move |_| {
            let context = reloaded.upgrade();
            async move {
                let context = context.ok_or("the application stops")?;
                let root = context.loader().configuration_root();
                crate::reload::describe(crate::reload::reload_and_log(context).await, &root)
            }
        }),
    );
    runtime.add_report(scafra_foundation::resilience::report(runtime.metrics()));
    runtime.add_report(Report::new(
        "startup",
        "Startup",
        describe(|_, context| startup(context)),
    ));
    runtime.add_report(Report::new(
        "routes",
        "Routes",
        describe(|program, context| program.route_list(context)),
    ));
    runtime.add_report(
        Report::new("loggers", "Log levels", || async {
            json!({"filter": scafra_foundation::log_filter()})
        })
        .action_with(
            "set",
            "Change",
            Input::Text("filter".into()),
            |input| async move {
                let filter = input["filter"]
                    .as_str()
                    .ok_or("write {\"filter\": \"info,shop::orders=debug\"}")?;
                let before = scafra_foundation::log_filter();
                scafra_foundation::set_log_filter(filter).map_err(|error| error.to_string())?;
                tracing::warn!(
                    target: "scafra::audit",
                    kind = "log_level_changed",
                    before,
                    now = filter,
                    "the level of the log was changed"
                );
                Ok(json!({"filter": filter}))
            },
        ),
    );
}

/// How long each component took. Those that wait for something start together,
/// so the sum can be more than the application needed.
pub(crate) fn startup(context: &GraphContext) -> Value {
    context
        .startup_times()
        .into_iter()
        .map(|(provider, time)| {
            let micros = u64::try_from(time.as_micros()).unwrap_or(u64::MAX);
            json!({"provider": provider, "microseconds": micros})
        })
        .collect()
}

/// The state of the migrations in the main database.
#[cfg(feature = "data")]
pub(crate) fn migrations(context: &GraphContext, database: &crate::Db) {
    let files = context.migrations();
    let database = database.clone();
    context
        .runtime()
        .add_report(Report::new("migrations", "Migrations", move || {
            let database = database.clone();
            async move {
                let migrations = crate::data::Migrations::new(files);
                match migrations.status(database.pool()).await {
                    Ok(status) => crate::commands::describe_status(&migrations, &status),
                    // The reason can name the server, and is in the log.
                    Err(_) => json!({"error": "the database did not answer"}),
                }
            }
        }));
}

/// The scheduled jobs, which can be started by hand.
#[cfg(feature = "jobs")]
pub(crate) fn jobs(context: &GraphContext, jobs: &crate::Jobs) {
    let seconds = |time: std::time::SystemTime| {
        time.duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_secs())
    };
    let (read, started) = (jobs.clone(), jobs.clone());
    context.runtime().add_report(
        Report::new("jobs", "Jobs", move || {
            let jobs = read.report();
            async move {
                jobs.iter()
                    .map(|job| {
                        json!({
                            "name": job.name,
                            "schedule": job.schedule,
                            "locked": job.locked,
                            "running": job.running,
                            "next": job.next.map(seconds),
                            "lastStarted": job.last_started.map(seconds),
                            "lastMilliseconds": job.last_duration.map(|time| time.as_millis() as u64),
                            "lastError": job.last_error,
                            "runs": job.runs,
                            "failures": job.failures,
                            "skipped": job.skipped,
                        })
                    })
                    .collect()
            }
        })
        .action_with("run", "Run now", Input::Row("name".into()), move |input| {
            let jobs = started.clone();
            async move {
                let name = input["name"].as_str().ok_or("write {\"name\": \"clean_up\"}")?;
                jobs.run(name).await.map_err(|error| error.to_string())?;
                Ok(json!({"name": name, "done": true}))
            }
        }),
    );
}

/// The latest requests with their statements, for the Dev UI.
#[cfg(feature = "devui")]
pub(crate) fn requests(context: &GraphContext) {
    use scafra_foundation::activity::{Request, RequestLog};

    /// A statement that is slower than this gets a warning.
    const SLOW: std::time::Duration = std::time::Duration::from_millis(100);
    /// So many equal statements in one request are a query for each row.
    const REPEATED: usize = 5;

    fn describe(request: &Request) -> Value {
        let (count, statements) = request.activity.statements();
        let mut times = std::collections::BTreeMap::<&str, usize>::new();
        for statement in &statements {
            *times.entry(&statement.sql).or_default() += 1;
        }
        let mut warnings = Vec::new();
        if let Some(most) = times.values().max().filter(|most| **most >= REPEATED) {
            warnings.push(format!(
                "one statement ran {most} times; load the rows together"
            ));
        }
        let slow = statements
            .iter()
            .filter(|statement| statement.duration >= SLOW)
            .count();
        if slow > 0 {
            warnings.push(format!("{slow} slow statement(s)"));
        }
        let milliseconds =
            |time: std::time::Duration| (time.as_secs_f64() * 10_000.0).round() / 10.0;
        json!({
            "at": request.at.duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_secs()),
            "method": request.method,
            "route": request.route,
            "status": request.status,
            "milliseconds": milliseconds(request.duration),
            "statements": count,
            "warning": warnings.join(", "),
            "sql": statements.iter().map(|statement| json!({
                "sql": statement.sql,
                "milliseconds": milliseconds(statement.duration),
                "failed": statement.failed,
            })).collect::<Vec<_>>(),
            "trace": request.trace_id,
        })
    }

    let log = RequestLog::default();
    context.runtime().share(log.clone());
    context.runtime().add_report(
        Report::new("requests", "Requests and SQL", move || {
            let requests = log.latest().iter().map(describe).collect();
            async move { requests }
        })
        .only_for_development(),
    );
}
