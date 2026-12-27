//! Who gets which value.

use chrono::{DateTime, Utc};
use scafra::prelude::CurrentUser;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::{flag::Known, Reason};

/// Who a flag is asked for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Audience {
    /// Decides about percentages: the name of the user in most cases.
    pub key: Option<String>,
    /// The name of the user.
    pub user: Option<String>,
    /// The roles of the user.
    pub roles: Vec<String>,
    /// The tenant of the user.
    pub tenant: Option<String>,
}

impl Audience {
    /// Somebody unknown.
    pub fn anyone() -> Self {
        Self::default()
    }

    /// The user of the request that is running now.
    pub fn current() -> Self {
        CurrentUser::current().map_or_else(Self::default, |user| Self::of(&user))
    }

    /// This user.
    pub fn of(user: &CurrentUser) -> Self {
        Self {
            key: user.name().map(str::to_owned),
            user: user.name().map(str::to_owned),
            roles: user.roles().map(str::to_owned).collect(),
            tenant: user.tenant().map(str::to_owned),
        }
    }

    /// Decides about percentages with something else, such as the tenant or a
    /// cookie of a visitor.
    pub fn with_key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }
}

/// One of several values. See [`Rule::split`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Part {
    /// What these users get.
    pub value: Value,
    /// How many of a hundred users.
    pub percent: f64,
}

/// Who gets another value than the one in the code.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
pub struct Rule {
    /// Keeps the rule, but gives everybody the value in the code.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub off: bool,
    /// What those who are meant get. Otherwise it is `true`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    /// The names of users.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub users: Vec<String>,
    /// Users with one of these roles.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub roles: Vec<String>,
    /// Users of these tenants.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tenants: Vec<String>,
    /// So many of a hundred users.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub percent: Option<f64>,
    /// Several values for different users, to see which is best. The others keep
    /// the value in the code.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub split: Vec<Part>,
    /// Not before this time.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<DateTime<Utc>>,
    /// Not after this time.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub until: Option<DateTime<Utc>>,
}

impl Rule {
    /// `true` for everybody.
    pub fn on() -> Self {
        Self::value(true)
    }

    /// `false` for everybody, whatever the code says.
    pub fn off() -> Self {
        Self::value(false)
    }

    /// This value for everybody.
    pub fn value(value: impl Into<Value>) -> Self {
        Self {
            value: Some(value.into()),
            ..Self::default()
        }
    }

    /// `true` for so many of a hundred users.
    pub fn percent(percent: f64) -> Self {
        Self::on().and_percent(percent)
    }

    /// Several values for different users.
    pub fn split<V: Into<Value>>(parts: impl IntoIterator<Item = (V, f64)>) -> Self {
        let part = |(value, percent): (V, f64)| Part {
            value: value.into(),
            percent,
        };
        Self {
            split: parts.into_iter().map(part).collect(),
            ..Self::default()
        }
    }

    /// Only for these users, and for others that are named too.
    pub fn for_users<I: Into<String>>(mut self, users: impl IntoIterator<Item = I>) -> Self {
        self.users.extend(users.into_iter().map(Into::into));
        self
    }

    /// Only for users with one of these roles, and for others that are named too.
    pub fn for_roles<I: Into<String>>(mut self, roles: impl IntoIterator<Item = I>) -> Self {
        self.roles.extend(roles.into_iter().map(Into::into));
        self
    }

    /// Only for users of these tenants, and for others that are named too.
    pub fn for_tenants<I: Into<String>>(mut self, tenants: impl IntoIterator<Item = I>) -> Self {
        self.tenants.extend(tenants.into_iter().map(Into::into));
        self
    }

    /// Only for so many of a hundred users, and for others that are named too.
    pub fn and_percent(mut self, percent: f64) -> Self {
        self.percent = Some(percent);
        self
    }

    /// Only between these times.
    pub fn between(mut self, from: DateTime<Utc>, until: DateTime<Utc>) -> Self {
        self.from = Some(from);
        self.until = Some(until);
        self
    }

    /// Why the rule does not fit a flag.
    pub(crate) fn problem(&self, flag: &Known) -> Option<String> {
        let wrong = |value: &Value| {
            (!(flag.fits)(value)).then(|| format!("`value` must be a {}, not {value}", flag.kind))
        };
        let is_percent = |percent: f64| (0.0..=100.0).contains(&percent);
        if self.split.is_empty() {
            if let Some(problem) = wrong(self.value.as_ref().unwrap_or(&Value::Bool(true))) {
                return Some(problem);
            }
        } else {
            if self.value.is_some() || self.percent.is_some() {
                return Some("use `split`, or `value` and `percent`".to_owned());
            }
            if let Some(problem) = self.split.iter().find_map(|part| wrong(&part.value)) {
                return Some(problem);
            }
            let sum = self.split.iter().map(|part| part.percent).sum::<f64>();
            if sum > 100.000_001 || !self.split.iter().all(|part| is_percent(part.percent)) {
                return Some("the percentages of `split` are more than 100".to_owned());
            }
        }
        if self.percent.is_some_and(|percent| !is_percent(percent)) {
            return Some("`percent` must be from 0 to 100".to_owned());
        }
        None
    }

    /// The value for somebody. `None` is the value in the code.
    pub(crate) fn resolve(
        &self,
        flag: &str,
        audience: &Audience,
        now: DateTime<Utc>,
    ) -> (Option<Value>, Reason) {
        if self.off {
            return (None, Reason::Disabled);
        }
        if self.from.is_some_and(|from| now < from) || self.until.is_some_and(|until| now >= until)
        {
            return (None, Reason::Default);
        }
        let is_named = |names: &[String], name: &Option<String>| {
            name.as_ref().is_some_and(|name| names.contains(name))
        };
        let named = is_named(&self.users, &audience.user)
            || is_named(&self.tenants, &audience.tenant)
            || self.roles.iter().any(|role| audience.roles.contains(role));
        let has_names =
            !(self.users.is_empty() && self.tenants.is_empty() && self.roles.is_empty());
        let place = || audience.key.as_ref().map(|key| place(flag, key));

        if !self.split.is_empty() {
            // The names say who takes part.
            if has_names && !named {
                return (None, Reason::Default);
            }
            let Some(place) = place() else {
                return (None, Reason::Default);
            };
            let mut end = 0.0;
            for part in &self.split {
                end += part.percent;
                if place < end {
                    return (Some(part.value.clone()), Reason::Split);
                }
            }
            return (None, Reason::Default);
        }
        let value = || Some(self.value.clone().unwrap_or(Value::Bool(true)));
        if named {
            return (value(), Reason::TargetingMatch);
        }
        match self.percent {
            None if has_names => (None, Reason::Default),
            None => (value(), Reason::Static),
            Some(percent) if percent >= 100.0 => (value(), Reason::Split),
            Some(percent) if place().is_some_and(|place| place < percent) => {
                (value(), Reason::Split)
            }
            Some(_) => (None, Reason::Default),
        }
    }
}

/// From 0 to 100, always the same for one flag and one key. It must stay as it
/// is, because users would change sides.
fn place(flag: &str, key: &str) -> f64 {
    let hash = Sha256::new()
        .chain_update(flag)
        .chain_update([0])
        .chain_update(key)
        .finalize();
    let number = u32::from_be_bytes([hash[0], hash[1], hash[2], hash[3]]);
    f64::from(number) / (f64::from(u32::MAX) + 1.0) * 100.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> DateTime<Utc> {
        DateTime::from_timestamp_millis(1_800_000_000_000).expect("a time")
    }

    fn person(name: &str) -> Audience {
        Audience {
            user: Some(name.to_owned()),
            roles: vec!["clerk".to_owned()],
            tenant: Some("acme".to_owned()),
            ..Audience::anyone().with_key(name)
        }
    }

    fn count(rule: &Rule, value: &Value) -> usize {
        let people = (0..10_000).map(|number| person(&format!("user-{number}")));
        let got = people.map(|person| rule.resolve("flag", &person, now()).0);
        got.filter(|got| got.as_ref() == Some(value)).count()
    }

    #[test]
    fn percentages_are_even_and_only_grow() {
        let yes = Value::Bool(true);
        for percent in [0.0, 1.0, 25.0, 100.0] {
            let there = count(&Rule::percent(percent), &yes) as f64 / 100.0;
            assert!((there - percent).abs() < 1.5, "{percent}: {there}");
        }
        for number in 0..500 {
            let person = person(&number.to_string());
            let is_in = |percent| Rule::percent(percent).resolve("a", &person, now()).0;
            assert!(is_in(20.0).is_none() || is_in(30.0).is_some());
        }
        // Written down, because the next version must give the same.
        assert!((place("new_checkout", "ada") - 72.1960).abs() < 0.001);
        // Other flags choose others.
        assert!((place("a", "ada") - place("b", "ada")).abs() > 0.001);
        let split = Rule::split([("a", 50.0), ("b", 30.0)]);
        assert!((count(&split, &"b".into()) as f64 / 100.0 - 30.0).abs() < 1.5);
    }

    #[test]
    fn names_and_percentages_add_up() {
        let now = now();
        let ask = |rule: &Rule, person: &Audience| rule.resolve("flag", person, now);
        let (ada, anyone) = (person("ada"), Audience::anyone());
        assert_eq!(ask(&Rule::on(), &anyone).1, Reason::Static);
        for rule in [
            Rule::percent(0.0).for_users(["ada"]),
            Rule::on().for_roles(["admin", "clerk"]),
            Rule::on().for_tenants(["acme"]).for_users(["eve"]),
        ] {
            assert_eq!(ask(&rule, &ada).1, Reason::TargetingMatch);
            assert_eq!(ask(&rule, &anyone), (None, Reason::Default));
        }
        // Nobody knows who that is, so it is not in a part of all.
        assert_eq!(ask(&Rule::percent(99.9), &anyone).0, None);
        assert!(ask(&Rule::percent(100.0), &anyone).0.is_some());
        let day = chrono::TimeDelta::days(1);
        assert!(ask(&Rule::on().between(now - day, now + day), &ada)
            .0
            .is_some());
        assert!(ask(&Rule::on().between(now + day, now + day), &ada)
            .0
            .is_none());
        assert!(ask(&Rule::on().between(now - day, now), &ada).0.is_none());
        let paused = Rule {
            off: true,
            ..Rule::on()
        };
        assert_eq!(ask(&paused, &ada), (None, Reason::Disabled));
    }
}
