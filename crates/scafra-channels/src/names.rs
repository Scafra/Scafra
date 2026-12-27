//! Names of channels, and who may follow them.

use std::{collections::BTreeMap, str::FromStr};

use async_trait::async_trait;
use scafra::prelude::*;

const LONGEST: usize = 300;

/// Decides who may follow the channels with a name like [`Self::pattern`].
#[async_trait]
pub trait ChannelRule: Send + Sync {
    /// Such as `orders/{id}`.
    fn pattern(&self) -> &str;

    /// `user` is `None` for a visitor who is not signed in. An error refuses
    /// too, and the client does not learn why.
    async fn allows(&self, user: Option<&CurrentUser>, channel: &Channel) -> Result<bool>;
}

/// A channel that somebody asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Channel {
    name: String,
    values: BTreeMap<String, String>,
}

impl Channel {
    /// `None` when the name is not like the pattern.
    pub(crate) fn matching(pattern: &str, name: &str) -> Option<Self> {
        let mut values = BTreeMap::new();
        let mut parts = name.split('/');
        for expected in pattern.split('/') {
            let part = parts.next()?;
            match expected
                .strip_prefix('{')
                .and_then(|rest| rest.strip_suffix('}'))
            {
                Some(value) => {
                    values.insert(value.to_owned(), part.to_owned());
                }
                None if expected == part => {}
                None => return None,
            }
        }
        parts.next().is_none().then(|| Self {
            name: name.to_owned(),
            values,
        })
    }

    /// The complete name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The part of the name that the pattern has in braces.
    pub fn get(&self, value: &str) -> Option<&str> {
        self.values.get(value).map(String::as_str)
    }

    /// The same as a type, such as a number.
    pub fn parse<T: FromStr>(&self, value: &str) -> Result<T> {
        self.get(value)
            .and_then(|text| text.parse().ok())
            .ok_or(AppError::NotFound)
    }
}

pub(crate) fn is_valid(name: &str) -> bool {
    name.len() <= LONGEST
        && !name.chars().any(char::is_control)
        && name.split('/').all(|part| !part.is_empty())
}

/// The channel of one user. No other name begins like this: [`is_valid`] is
/// `false` for it, so it cannot be asked for either.
pub(crate) fn of_user(user: &CurrentUser) -> Option<String> {
    let tenant = user.tenant().unwrap_or_default();
    // The length keeps `a` in `b/c` apart from `a/b` in `c`.
    Some(format!("//{}/{tenant}/{}", tenant.len(), user.name()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_compared_part_by_part() {
        let channel = Channel::matching("orders/{id}/lines", "orders/7/lines").unwrap();
        assert_eq!(channel.parse::<u64>("id").unwrap(), 7);
        assert!(channel.parse::<u64>("other").is_err());
        for other in ["orders/7", "orders/7/lines/1", "order/7/lines", "orders"] {
            assert_eq!(Channel::matching("orders/{id}/lines", other), None);
        }
    }

    #[test]
    fn users_have_names_that_nobody_can_ask_for() {
        let of = |name: &str, tenant: Option<&str>| {
            let user = CurrentUser::new(name);
            of_user(&match tenant {
                Some(tenant) => user.with_tenant(tenant),
                None => user,
            })
            .unwrap()
        };
        let all = [
            of("anna", None),
            of("anna", Some("north")),
            of("anna", Some("south")),
            of("b/anna", Some("a")),
            of("anna", Some("a/b")),
        ];
        for (index, name) in all.iter().enumerate() {
            assert!(!is_valid(name));
            assert!(!all[..index].contains(name));
        }
        assert!(is_valid("orders/7") && !is_valid("orders//7") && !is_valid("a\nb"));
    }
}
