//! Reads the configuration again while the application runs.
//!
//! What changes at once is `logging.level` and every
//! [`LiveSettings`](crate::LiveSettings). Everything else needs a restart, and
//! the log says so.

use std::time::Duration;

use scafra_config::{ConfigError, ConfigLoader};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{__private::GraphContext, context::WeakContext, Config};

/// The section `configuration` of the configuration.
#[derive(Debug, Clone, Default, Serialize, Deserialize, Config)]
#[config(prefix = "configuration")]
#[serde(default, deny_unknown_fields)]
pub struct ReloadSettings {
    /// How often the files are read again, or 0 for never. What cannot change
    /// while the application runs is only reported.
    pub reload_seconds: u64,
}

/// What reading the configuration again has done.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Reloaded {
    /// The sections with new values, and `logging.level`.
    pub(crate) changed: Vec<String>,
    /// What says something else now, and is only read when the program starts.
    pub(crate) need_restart: Vec<String>,
}

/// Reads one section from the files again.
type ReadAgain = Box<dyn Fn(&ConfigLoader) -> Result<Again, ConfigError> + Send + Sync>;

/// A section that somebody has read.
pub(crate) struct Section {
    /// The type, because two types can read the same section.
    pub(crate) name: &'static str,
    pub(crate) prefix: &'static str,
    pub(crate) again: ReadAgain,
}

pub(crate) enum Again {
    Same,
    Changed(scafra_config::Apply),
    NeedsRestart,
}

/// Checks everything before it changes anything.
pub(crate) fn reload(context: &GraphContext) -> Result<Reloaded, Vec<String>> {
    ConfigLoader::with_fresh_imports(|| read(context))
}

fn read(context: &GraphContext) -> Result<Reloaded, Vec<String>> {
    let loader = context.loader();
    let mut problems = match loader.unknown_keys() {
        Ok(unknown) => unknown.iter().map(ToString::to_string).collect(),
        Err(error) => error.report(),
    };
    let mut reloaded = Reloaded::default();
    let mut changes = Vec::new();
    for section in context.sections().iter() {
        match (section.again)(loader) {
            Ok(Again::Same) => {}
            Ok(Again::Changed(apply)) => {
                reloaded.changed.push(section.prefix.to_owned());
                changes.push(apply);
            }
            Ok(Again::NeedsRestart) => reloaded.need_restart.push(section.prefix.to_owned()),
            Err(error) => problems.extend(error.report()),
        }
    }
    let new = match loader.load_validated::<scafra_config::ScafraConfig>() {
        Ok(new) => Some(new),
        Err(error) => {
            problems.extend(error.report());
            None
        }
    };
    let (Some(new), Ok(old)) = (new, context.config()) else {
        return Err(problems);
    };
    if !problems.is_empty() {
        return Err(problems);
    }
    let level = new.logging.level;
    if level != context.log_level().unwrap_or(old.logging.level) {
        // `RUST_LOG` wins, and another program may own the log.
        if scafra_foundation::change_log_level(level) == Ok(true) {
            reloaded.changed.push("logging.level".to_owned());
        }
        context.set_log_level(level);
    }
    let as_value = |config| serde_json::to_value(config).unwrap_or_default();
    let mut differences = Vec::new();
    compare(&as_value(old), &as_value(&new), "", &mut differences);
    differences.retain(|key| key != "logging.level");
    reloaded.need_restart.extend(differences);
    changes.into_iter().for_each(|apply| apply());
    Ok(reloaded)
}

/// The keys with different values. A secret is never part of either value.
fn compare(old: &Value, new: &Value, path: &str, found: &mut Vec<String>) {
    match (old, new) {
        (Value::Object(old), Value::Object(new)) => {
            let added = new.keys().filter(|key| !old.contains_key(*key));
            for key in old.keys().chain(added) {
                let path = match path {
                    "" => key.clone(),
                    path => format!("{path}.{key}"),
                };
                let value = |object: &serde_json::Map<String, Value>| {
                    object.get(key).cloned().unwrap_or_default()
                };
                compare(&value(old), &value(new), &path, found);
            }
        }
        (old, new) if old != new => found.push(path.to_owned()),
        _ => {}
    }
}

/// Reads the files and perhaps a service, so it has a thread of its own.
pub(crate) async fn reload_and_log(context: GraphContext) -> Result<Reloaded, Vec<String>> {
    let result = tokio::task::spawn_blocking(move || reload(&context)).await;
    let result = result.unwrap_or_else(|error| Err(vec![error.to_string()]));
    if let Ok(reloaded) = &result {
        if !reloaded.changed.is_empty() {
            tracing::warn!(
                target: "scafra::audit",
                kind = "configuration_changed",
                changed = reloaded.changed.join(", "),
                "the configuration was read again, and new values apply"
            );
        }
    }
    result
}

/// The answer to an operator who asked for the files to be read again. The
/// log names the files in full, but a client of the server sees them only
/// relative to the configuration directory, such as `application.yaml:3`.
pub(crate) fn describe(
    result: Result<Reloaded, Vec<String>>,
    root: &std::path::Path,
) -> Result<Value, String> {
    let directory = format!("`{}{}", root.display(), std::path::MAIN_SEPARATOR);
    let reloaded = result.map_err(|problems| problems.join("\n").replace(&directory, "`"))?;
    Ok(json!({"changed": reloaded.changed, "needRestart": reloaded.need_restart}))
}

pub(crate) fn settings(context: &GraphContext) -> Result<ReloadSettings, ConfigError> {
    let settings = crate::__private::load_settings::<ReloadSettings>(context)?;
    if settings.reload_seconds > 86_400 {
        return Err(ConfigError::Validation(
            "`configuration.reload_seconds`: must be from 0 to 86400".to_owned(),
        ));
    }
    Ok((*settings).clone())
}

/// Stops with the application.
pub(crate) struct Watch(tokio::task::JoinHandle<()>);

impl Drop for Watch {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Reads the files again and again, when the configuration asks for that.
pub(crate) fn watch(context: &GraphContext) -> Result<Option<Watch>, ConfigError> {
    let seconds = settings(context)?.reload_seconds;
    let every = Duration::from_secs(seconds);
    Ok((seconds > 0).then(|| Watch(tokio::spawn(repeat(context.downgrade(), every)))))
}

async fn repeat(context: WeakContext, every: Duration) {
    // One line for each new problem, and not one for each time.
    let (mut problems, mut waiting) = (Vec::new(), Vec::new());
    loop {
        tokio::time::sleep(every).await;
        let Some(context) = context.upgrade() else {
            return;
        };
        match reload_and_log(context).await {
            Ok(reloaded) => {
                if waiting != reloaded.need_restart {
                    if !reloaded.need_restart.is_empty() {
                        let keys = reloaded.need_restart.join(", ");
                        tracing::warn!(
                            keys,
                            "changed in the configuration, and used after a restart"
                        );
                    }
                    waiting = reloaded.need_restart;
                }
                problems.clear();
            }
            Err(found) if found != problems => {
                let text = found.join("; ");
                tracing::error!(problems = %text, "the new configuration is not valid, so the old one stays");
                problems = found;
            }
            Err(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, path::PathBuf, sync::Arc};

    use super::*;
    use crate::{__private::load_live, __private::load_settings, LiveSettings};

    #[derive(Debug, Clone, Serialize, Deserialize, Config)]
    #[config(prefix = "reload_test")]
    #[serde(default)]
    struct Limits {
        #[validate(range(min = 1))]
        most: u32,
    }

    impl Default for Limits {
        fn default() -> Self {
            Self { most: 10 }
        }
    }

    #[derive(Debug, Clone, Default, Serialize, Deserialize, Config)]
    #[config(prefix = "reload_fixed")]
    #[serde(default)]
    struct Fixed {
        name: String,
    }

    struct Place(PathBuf);

    impl Place {
        fn new() -> Self {
            let name = format!(
                "scafra-reload-{}",
                scafra_foundation::correlation::random_id()
            );
            let place = std::env::temp_dir().join(name);
            fs::create_dir(&place).unwrap();
            Self(place)
        }

        fn write(&self, text: &str) {
            fs::write(self.0.join("application.yaml"), text).unwrap();
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn start(place: &Place) -> (GraphContext, LiveSettings<Limits>) {
        let context = GraphContext::new(ConfigLoader::new().config_dir(&place.0));
        context.config().unwrap();
        let live = load_live::<Limits>(&context).unwrap();
        load_settings::<Fixed>(&context).unwrap();
        (context, live)
    }

    #[test]
    fn live_settings_change_and_the_rest_waits_for_a_restart() {
        let place = Place::new();
        place.write("reload_test: { most: 5 }\nreload_fixed: { name: a }\nserver: { port: 8080 }");
        let (context, live) = start(&place);
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let follower = Arc::clone(&seen);
        live.on_change(move |limits| follower.lock().unwrap().push(limits.most));
        assert_eq!(live.now().most, 5);
        assert_eq!(reload(&context).unwrap(), Reloaded::default());

        place.write("reload_test: { most: 6 }\nreload_fixed: { name: b }\nserver: { port: 9090 }");
        let reloaded = reload(&context).unwrap();
        assert_eq!(reloaded.changed, ["reload_test"]);
        assert_eq!(reloaded.need_restart, ["reload_fixed", "server.port"]);
        assert_eq!(live.now().most, 6);
        assert_eq!(*seen.lock().unwrap(), [6]);
    }

    #[test]
    fn a_new_level_of_the_log_applies_at_once_and_a_wrong_one_never() {
        let place = Place::new();
        place.write("logging: { level: info }");
        let (context, _live) = start(&place);
        scafra_foundation::init_runtime_logging(&context.config().unwrap().logging);
        if std::env::var_os("RUST_LOG").is_some() {
            return;
        }
        assert_eq!(scafra_foundation::log_filter().as_deref(), Some("info"));

        place.write("logging: { level: debug }");
        assert_eq!(reload(&context).unwrap().changed, ["logging.level"]);
        assert_eq!(scafra_foundation::log_filter().as_deref(), Some("debug"));
        assert_eq!(reload(&context).unwrap(), Reloaded::default());

        place.write("logging: { level: loud }");
        reload(&context).unwrap_err();
        assert_eq!(scafra_foundation::log_filter().as_deref(), Some("debug"));
    }

    #[test]
    fn one_wrong_value_refuses_everything_that_was_changed() {
        let place = Place::new();
        place.write("reload_test: { most: 5 }");
        let (context, live) = start(&place);
        for wrong in [
            "reload_test: { most: 0 }",
            "reload_test: { most: many }",
            "reload_test: { most: 7 }\nserver: { port: none }",
            "reload_test: { most: 7 }\nlogging: { level: loud }",
            "reload_test: { most: 7 }\nserwer: { port: 1 }",
            "reload_test: { most: 7",
        ] {
            place.write(wrong);
            let problems = reload(&context).expect_err(wrong);
            assert!(!problems.is_empty(), "{wrong}");
            assert_eq!(live.now().most, 5, "{wrong}");
        }
        place.write("reload_test: { most: 7 }");
        assert_eq!(reload(&context).unwrap().changed, ["reload_test"]);
        assert_eq!(live.now().most, 7);
    }

    #[test]
    fn an_operator_reads_the_line_but_not_the_folder_of_the_file() {
        let place = Place::new();
        place.write("reload_test: { most: 5 }");
        let (context, _live) = start(&place);
        place.write("# Limits.\nreload_test: { most: 0 }\nserwer: { port: 1 }\n");
        let problems = reload(&context).unwrap_err();
        // The log has the whole path.
        let folder = place.0.display().to_string();
        assert!(
            problems.iter().any(|line| line.contains(&folder)),
            "{problems:?}"
        );
        let answer = describe(Err(problems), &context.loader().configuration_root()).unwrap_err();
        assert!(
            answer.contains("`reload_test.most` from `application.yaml:2`: must"),
            "{answer}"
        );
        assert!(
            answer.contains("`serwer.port` from `application.yaml:3` is unknown"),
            "{answer}"
        );
        assert!(!answer.contains(&folder), "{answer}");
    }
}
