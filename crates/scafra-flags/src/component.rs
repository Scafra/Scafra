//! The component that is asked.

use std::{
    collections::{BTreeMap, HashMap},
    sync::{PoisonError, RwLock},
};

use chrono::{DateTime, Utc};
#[cfg(feature = "database")]
use scafra::data::DefaultDriver;
use scafra::{
    extension::Extension,
    prelude::*,
    reports::{Input, Report},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{flag::Known, Audience, Details, Flag, FlagError, FlagSource, FlagValue, Reason, Rule};

/// The statements that make the table, for every database.
#[cfg(feature = "database")]
const TABLE: &str = "create table if not exists scafra_flags (
    name varchar(200) not null primary key,
    rule_text text not null,
    changed_at bigint not null,
    changed_by varchar(200)
)";

/// The section `flags` of the configuration.
#[derive(Debug, Clone, Serialize, Deserialize, Config)]
#[config(prefix = "flags")]
#[serde(default, deny_unknown_fields)]
pub struct FlagsSettings {
    /// The rules by the names of the flags, in small letters.
    pub rules: BTreeMap<String, Rule>,
    /// How soon a change by another instance is seen.
    pub refresh_ms: u64,
}

impl Default for FlagsSettings {
    fn default() -> Self {
        Self {
            rules: BTreeMap::new(),
            refresh_ms: 5_000,
        }
    }
}

/// A rule that was made while the application runs.
#[derive(Debug, Clone, PartialEq)]
struct Changed {
    rule: Rule,
    at: i64,
    by: Option<String>,
}

type Rules = HashMap<&'static str, Arc<Changed>>;

/// Answers what a flag is for somebody. Inject it.
#[derive(Clone)]
pub struct Flags(Arc<State>);

struct State {
    known: BTreeMap<String, Known>,
    /// From the configuration, by the names in the code.
    configured: HashMap<&'static str, Rule>,
    changed: RwLock<Arc<Rules>>,
    source: Option<Arc<dyn FlagSource>>,
    clock: Clock,
    audit: Audit,
    #[cfg(feature = "database")]
    database: Db<DefaultDriver>,
    /// Reading the table must not undo a change that is being saved.
    #[cfg(feature = "database")]
    saving: tokio::sync::Mutex<()>,
}

impl std::fmt::Debug for Flags {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Flags")
            .field("known", &self.0.known.keys())
            .finish_non_exhaustive()
    }
}

fn known() -> Result<BTreeMap<String, Known>, FlagError> {
    let mut all = BTreeMap::new();
    for flag in inventory::iter::<Known>() {
        if all.insert(flag.name(), *flag).is_some() {
            return Err(FlagError::Twice(flag.name()));
        }
    }
    Ok(all)
}

fn check(flag: &Known, rule: &Rule) -> Result<(), FlagError> {
    match rule.problem(flag) {
        Some(problem) => Err(FlagError::Rule(flag.name(), problem)),
        None => Ok(()),
    }
}

impl Flags {
    /// Whether the flag is on for the user of this request.
    pub fn is_on(&self, flag: &Flag<bool>) -> bool {
        self.get(flag)
    }

    /// The value for the user of this request.
    pub fn get<T: FlagValue>(&self, flag: &Flag<T>) -> T::Owned {
        // Most flags have no rule most of the time.
        if self.0.source.is_none() && !self.has_rule(flag.constant) {
            return flag.default.owned();
        }
        self.details(flag, &Audience::current()).value
    }

    /// The value for somebody, and why.
    pub fn details<T: FlagValue>(&self, flag: &Flag<T>, audience: &Audience) -> Details<T::Owned> {
        let (value, reason) = match &self.0.source {
            Some(source) => match source.resolve(&flag.name(), audience) {
                Some((value, reason)) => (Some(value), reason),
                None => (None, Reason::Default),
            },
            None => self.resolve(flag.constant, audience),
        };
        let read = value.map(|value| {
            T::read(&value).ok_or_else(|| {
                tracing::error!(flag = flag.name(), %value, "a flag got a value of another type");
            })
        });
        match read {
            Some(Ok(value)) => Details { value, reason },
            Some(Err(())) => Details {
                value: flag.default.owned(),
                reason: Reason::Error,
            },
            None => Details {
                value: flag.default.owned(),
                reason,
            },
        }
    }

    fn changed(&self) -> Arc<Rules> {
        let changed = self.0.changed.read();
        Arc::clone(&changed.unwrap_or_else(PoisonError::into_inner))
    }

    fn has_rule(&self, constant: &str) -> bool {
        self.0.configured.contains_key(constant) || self.changed().contains_key(constant)
    }

    fn now(&self) -> DateTime<Utc> {
        DateTime::from_timestamp_millis(self.0.clock.unix_millis()).unwrap_or_default()
    }

    fn resolve(&self, constant: &str, audience: &Audience) -> (Option<Value>, Reason) {
        let changed = self.changed();
        let rule = match changed.get(constant) {
            Some(changed) => &changed.rule,
            None => match self.0.configured.get(constant) {
                Some(rule) => rule,
                None => return (None, Reason::Default),
            },
        };
        // The name in small letters is what the percentage is made of.
        rule.resolve(&constant.to_ascii_lowercase(), audience, self.now())
    }

    /// Makes the rule for a flag, which wins over the configuration. This
    /// instance has it at once, and the others soon.
    pub async fn set<T: FlagValue>(&self, flag: &Flag<T>, rule: Rule) -> Result<(), FlagError> {
        self.set_named(&flag.name(), rule).await
    }

    /// The same for a flag that is known by its name only.
    pub async fn set_named(&self, name: &str, rule: Rule) -> Result<(), FlagError> {
        let flag = self.flag(name)?;
        check(&flag, &rule)?;
        let user = CurrentUser::current();
        let user = user.as_ref().and_then(CurrentUser::name);
        let changed = Changed {
            rule,
            at: self.0.clock.unix_millis(),
            by: user.map(str::to_owned),
        };
        let text = serde_json::to_string(&changed.rule).unwrap_or_default();
        #[cfg(feature = "database")]
        let _saving = self.0.saving.lock().await;
        #[cfg(feature = "database")]
        self.save(&flag.name(), &text, &changed).await?;
        self.replace(|rules| {
            rules.insert(flag.constant, Arc::new(changed));
        });
        self.record("flag_changed", &flag, &text).await;
        Ok(())
    }

    /// Goes back to the configuration, or to the value in the code.
    pub async fn reset<T: FlagValue>(&self, flag: &Flag<T>) -> Result<(), FlagError> {
        self.reset_named(&flag.name()).await
    }

    /// The same for a flag that is known by its name only.
    pub async fn reset_named(&self, name: &str) -> Result<(), FlagError> {
        let flag = self.flag(name)?;
        #[cfg(feature = "database")]
        let _saving = self.0.saving.lock().await;
        #[cfg(feature = "database")]
        self.0
            .database
            .statement("delete from scafra_flags where name = ?")
            .bind(flag.name())
            .independent()
            .execute()
            .await?;
        self.replace(|rules| {
            rules.remove(flag.constant);
        });
        self.record("flag_reset", &flag, "").await;
        Ok(())
    }

    fn flag(&self, name: &str) -> Result<Known, FlagError> {
        if self.0.source.is_some() {
            return Err(FlagError::Elsewhere);
        }
        let known = self.0.known.get(name).copied();
        known.ok_or_else(|| FlagError::Unknown(name.to_owned()))
    }

    fn replace(&self, change: impl FnOnce(&mut Rules)) {
        let mut changed = self
            .0
            .changed
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        change(Arc::make_mut(&mut changed));
    }

    async fn record(&self, kind: &'static str, flag: &Known, detail: &str) {
        let user = CurrentUser::current();
        let user = user.as_ref().and_then(CurrentUser::name);
        let mut event = AuditEvent::new(kind).target(flag.name()).detail(detail);
        if let Some(user) = user {
            event = event.user_name(user);
        }
        self.0.audit.record(event).await;
    }

    #[cfg(feature = "database")]
    async fn save(&self, name: &str, text: &str, changed: &Changed) -> Result<(), FlagError> {
        // Outside a transaction, because other instances must not see less than
        // this one.
        let update = || {
            self.0
                .database
                .statement(
                    "update scafra_flags set rule_text = ?, changed_at = ?, changed_by = ? \
                     where name = ?",
                )
                .bind(text)
                .bind(changed.at)
                .bind(changed.by.clone())
                .bind(name)
                .independent()
                .execute()
        };
        if update().await? == 0 {
            let added = self
                .0
                .database
                .insert_if_missing(
                    "scafra_flags",
                    "name, rule_text, changed_at, changed_by",
                    "?, ?, ?, ?",
                )
                .bind(name)
                .bind(text)
                .bind(changed.at)
                .bind(changed.by.clone())
                .independent()
                .execute()
                .await?;
            if added == 0 {
                // Another instance was faster, or nothing was different.
                update().await?;
            }
        }
        Ok(())
    }

    /// Reads what every instance has changed.
    #[cfg(feature = "database")]
    async fn load(&self) -> Result<(), FlagError> {
        let _saving = self.0.saving.lock().await;
        let rows = self
            .0
            .database
            .statement("select name, rule_text, changed_at, changed_by from scafra_flags")
            .independent()
            .fetch_all()
            .await?;
        let mut rules = Rules::new();
        for row in rows {
            // Another version of the application can have other flags.
            let Some(flag) = self.0.known.get(&row.text("name")?) else {
                continue;
            };
            let rule = serde_json::from_str::<Rule>(&row.text("rule_text")?);
            match rule {
                Ok(rule) if rule.problem(flag).is_none() => {
                    let changed = Changed {
                        rule,
                        at: row.integer("changed_at")?,
                        by: row.optional_text("changed_by")?,
                    };
                    rules.insert(flag.constant, Arc::new(changed));
                }
                _ => tracing::warn!(
                    flag = flag.name(),
                    "the saved rule does not fit this version, and is not used"
                ),
            }
        }
        self.replace(|known| *known = rules);
        Ok(())
    }

    fn describe(&self) -> Value {
        let changed = self.changed();
        let rows = self.0.known.values().map(|flag| {
            let change = changed.get(flag.constant);
            let configured = self.0.configured.get(flag.constant);
            let (rule, from) = match (&self.0.source, change, configured) {
                (Some(_), ..) => (None, "another service"),
                (None, Some(change), _) => (Some(&change.rule), "changed here"),
                (None, None, Some(rule)) => (Some(rule), "configuration"),
                (None, None, None) => (None, "code"),
            };
            json!({
                "name": flag.name(),
                "description": flag.text.trim(),
                "type": flag.kind,
                "default": flag.default(),
                "rule": rule.map(|rule| serde_json::to_string(rule).unwrap_or_default()),
                "from": from,
                "changedAt": change.map(|change| change.at / 1000),
                "changedBy": change.and_then(|change| change.by.as_deref()),
            })
        });
        rows.collect()
    }

    fn report(&self) -> Report {
        let row = || Input::Row("name".into());
        let read = self.clone();
        let with = |change: fn(Flags, String, Value) -> Change| {
            let flags = self.clone();
            move |input: Value| {
                let flags = flags.clone();
                async move {
                    let name = input["name"].as_str().ok_or("write {\"name\": \"...\"}")?;
                    let changed = change(flags, name.to_owned(), input.clone()).await;
                    changed.map_err(|error| error.to_string())?;
                    Ok(json!({"name": name}))
                }
            }
        };
        Report::new("flags", "Feature flags", move || {
            let flags = read.describe();
            async move { flags }
        })
        .action_with(
            "on",
            "On",
            row(),
            with(|flags, name, _| {
                Box::pin(async move { flags.set_named(&name, Rule::on()).await })
            }),
        )
        .action_with(
            "off",
            "Off",
            row(),
            with(|flags, name, _| {
                Box::pin(async move { flags.set_named(&name, Rule::off()).await })
            }),
        )
        .action_with(
            "set",
            "Use",
            Input::RowText("name".into(), "rule".into()),
            with(|flags, name, input| {
                Box::pin(async move {
                    let text = input["rule"].as_str().unwrap_or_default();
                    let rule =
                        written(text).map_err(|problem| FlagError::Rule(name.clone(), problem))?;
                    flags.set_named(&name, rule).await
                })
            }),
        )
        .action_with(
            "reset",
            "Reset",
            row(),
            with(|flags, name, _| Box::pin(async move { flags.reset_named(&name).await })),
        )
    }
}

type Change =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), FlagError>> + Send + 'static>>;

/// What a person writes: `25%`, a rule such as `{"roles": ["staff"]}`, or a
/// value.
fn written(text: &str) -> Result<Rule, String> {
    let text = text.trim();
    if let Some(percent) = text.strip_suffix('%') {
        let percent = percent.trim().parse::<f64>();
        return percent
            .map(Rule::percent)
            .map_err(|_| "write a percentage such as 25%".to_owned());
    }
    match serde_json::from_str::<Value>(text) {
        Ok(rule @ Value::Object(_)) => {
            serde_json::from_value(rule).map_err(|error| error.to_string())
        }
        Ok(value) => Ok(Rule::value(value)),
        Err(_) if text.starts_with('{') => Err("it is not JSON".to_owned()),
        Err(_) => Ok(Rule::value(text)),
    }
}

/// The parts that both ways to make [`Flags`] have together.
fn made(
    settings: &FlagsSettings,
    source: Option<Arc<dyn FlagSource>>,
    clock: Clock,
    audit: Audit,
    #[cfg(feature = "database")] database: Db,
) -> Result<Flags, FlagError> {
    let known = known()?;
    let mut configured = HashMap::new();
    for (name, rule) in &settings.rules {
        let flag = known.get(name);
        let flag = flag.ok_or_else(|| FlagError::Unknown(name.clone()))?;
        check(flag, rule)?;
        configured.insert(flag.constant, rule.clone());
    }
    Ok(Flags(Arc::new(State {
        known,
        configured,
        changed: RwLock::default(),
        source,
        clock,
        audit,
        #[cfg(feature = "database")]
        database,
        #[cfg(feature = "database")]
        saving: tokio::sync::Mutex::default(),
    })))
}

#[cfg(feature = "database")]
impl AsyncResource for Flags {
    type ShutdownError = std::convert::Infallible;

    async fn shutdown(
        &self,
        _reason: ShutdownReason,
        _policy: ShutdownPolicy,
    ) -> Result<(), Self::ShutdownError> {
        Ok(())
    }
}

/// Makes the [`Flags`] of the configuration.
#[cfg(feature = "database")]
#[provides(default)]
pub async fn flags(
    settings: Settings<FlagsSettings>,
    source: Option<Arc<dyn FlagSource>>,
    clock: Clock,
    audit: Audit,
    database: Db,
    extension: Extension,
) -> Result<Flags, FlagError> {
    let is_ours = source.is_none();
    let flags = made(&settings, source, clock, audit, database)?;
    if is_ours {
        let ready = extension.table(&flags.0.database, "scafra_flags", TABLE);
        ready.await?;
        flags.load().await?;
        if !extension.is_test() {
            let every = std::time::Duration::from_millis(settings.refresh_ms.max(100));
            let state = Arc::downgrade(&flags.0);
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(every).await;
                    let Some(state) = state.upgrade() else {
                        return;
                    };
                    if let Err(error) = Flags(state).load().await {
                        tracing::warn!(%error, "the flags could not be read again, and stay as they are");
                    }
                }
            });
        }
    }
    extension.report(flags.report());
    Ok(flags)
}

/// Makes the [`Flags`] of the configuration.
#[cfg(not(feature = "database"))]
#[provides(default)]
pub fn flags(
    settings: Settings<FlagsSettings>,
    source: Option<Arc<dyn FlagSource>>,
    clock: Clock,
    audit: Audit,
    extension: Extension,
) -> Result<Flags, FlagError> {
    let flags = made(&settings, source, clock, audit)?;
    extension.report(flags.report());
    Ok(flags)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn people_write_rules_in_three_ways() {
        assert_eq!(written(" 25 % "), Ok(Rule::percent(25.0)));
        assert_eq!(written("true"), Ok(Rule::on()));
        assert_eq!(written("12"), Ok(Rule::value(12)));
        assert_eq!(written("Get it"), Ok(Rule::value("Get it")));
        let staff = written("{\"roles\": [\"staff\"]}").expect("a rule");
        assert_eq!(staff.roles, ["staff"]);
        for wrong in ["{", "{\"role\": 1}", "a%"] {
            assert!(written(wrong).is_err(), "{wrong}");
        }
    }
}
