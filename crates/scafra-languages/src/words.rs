//! The messages of every language.

use std::{borrow::Cow, collections::BTreeSet, fmt, sync::Arc};

use fluent_bundle::{concurrent::FluentBundle, FluentArgs, FluentResource, FluentValue};
use fluent_syntax::ast::Entry;
use unic_langid::LanguageIdentifier;

use crate::{common, negotiate, numbers};

/// Why the languages cannot be used.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum LanguageError {
    /// There is no file at all.
    #[error("name at least one language")]
    None,
    /// The name of a language is not one.
    #[error("`{0}` is not the name of a language, such as `da` or `pt-BR`")]
    Name(String),
    /// The same language is there twice.
    #[error("the language `{0}` is there twice")]
    Twice(String),
    /// A file cannot be read.
    #[error("the messages in `{language}` have a mistake at line {line}: {reason}")]
    Syntax {
        /// Whose file it is.
        language: String,
        /// Where in the file.
        line: usize,
        /// What was expected.
        reason: String,
    },
    /// Readers of one language would miss something.
    #[error("the language `{language}` has no message for: {}", .messages.join(", "))]
    Missing {
        /// Whose file it is.
        language: String,
        /// What is in another language.
        messages: Vec<String>,
    },
}

/// A value in a message: a text or a number. Numbers are written as the language
/// does, `1,200` or `1.200`, and choose between one and many. Give a year or the
/// number of an order as a text.
#[derive(Debug, Clone)]
pub struct Value(FluentValue<'static>);

impl From<&str> for Value {
    fn from(text: &str) -> Self {
        Self(FluentValue::String(Cow::Owned(text.to_owned())))
    }
}

impl From<String> for Value {
    fn from(text: String) -> Self {
        Self(FluentValue::String(Cow::Owned(text)))
    }
}

macro_rules! numbers {
    ($($kind:ty),*) => {$(
        impl From<$kind> for Value {
            fn from(number: $kind) -> Self {
                Self(FluentValue::from(number))
            }
        }
    )*};
}
numbers!(i8, i16, i32, i64, isize, u8, u16, u32, u64, usize, f32, f64);

struct Language {
    name: String,
    bundle: FluentBundle<FluentResource>,
}

/// The languages of the application. Provide them with `#[provides]`.
#[derive(Clone)]
pub struct Languages(Arc<Vec<Language>>);

impl fmt::Debug for Languages {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("Languages")
            .field(&self.names())
            .finish()
    }
}

/// The messages and terms of a file, with their attributes.
fn entries(resource: &FluentResource) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for entry in resource.entries() {
        let (name, attributes) = match entry {
            Entry::Message(message) => (message.id.name.to_owned(), &message.attributes),
            Entry::Term(term) => (format!("-{}", term.id.name), &term.attributes),
            _ => continue,
        };
        for attribute in attributes {
            names.insert(format!("{name}.{}", attribute.id.name));
        }
        names.insert(name);
    }
    names
}

fn parse(language: &str, text: &str) -> Result<FluentResource, LanguageError> {
    FluentResource::try_new(text.to_owned()).map_err(|(_, errors)| {
        let first = errors.first();
        let place = first.map_or(0, |error| error.pos.start).min(text.len());
        LanguageError::Syntax {
            language: language.to_owned(),
            line: text.as_bytes()[..place]
                .iter()
                .filter(|byte| **byte == b'\n')
                .count()
                + 1,
            reason: first.map_or_else(String::new, |error| error.kind.to_string()),
        }
    })
}

impl Languages {
    /// Names and texts in the format Fluent. The first is used for a reader who
    /// understands none of them.
    pub fn new<'a>(
        languages: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> Result<Self, LanguageError> {
        let mut read = Vec::new();
        for (name, text) in languages {
            let id: LanguageIdentifier = name
                .parse()
                .map_err(|_| LanguageError::Name(name.to_owned()))?;
            if read
                .iter()
                .any(|(known, ..): &(String, _, _)| known.eq_ignore_ascii_case(name))
            {
                return Err(LanguageError::Twice(name.to_owned()));
            }
            read.push((name.to_owned(), id, parse(name, text)?));
        }
        if read.is_empty() {
            return Err(LanguageError::None);
        }
        let common = |name: &str| {
            let names = common::ALL.map(|(name, _)| name);
            negotiate::find(name, &names).map(|at| common::ALL[at].1)
        };
        // What is ours is there in the common languages, so it is only missing
        // in the others.
        let ours = entries(&parse("en", common::ENGLISH)?);
        let every = read
            .iter()
            .flat_map(|(.., resource)| entries(resource))
            .collect::<BTreeSet<_>>();
        let mut languages = Vec::new();
        for (name, id, resource) in read {
            let own = entries(&resource);
            let messages = every
                .difference(&own)
                .filter(|message| common(&name).is_none() || !ours.contains(*message))
                .cloned()
                .collect::<Vec<_>>();
            if !messages.is_empty() {
                return Err(LanguageError::Missing {
                    language: name,
                    messages,
                });
            }
            let mut bundle = FluentBundle::new_concurrent(vec![id]);
            // The marks around values are for texts that mix directions. They
            // would also be in mail and in JSON, where nobody expects them.
            bundle.set_use_isolating(false);
            bundle.set_formatter(Some(numbers::formatter(&name)));
            if let Some(text) = common(&name) {
                bundle.add_resource_overriding(parse(&name, text)?);
            }
            bundle.add_resource_overriding(resource);
            languages.push(Language { name, bundle });
        }
        Ok(Self(Arc::new(languages)))
    }

    /// Every language, the first one first.
    pub fn names(&self) -> Vec<&str> {
        self.0
            .iter()
            .map(|language| language.name.as_str())
            .collect()
    }

    /// The words of a language, such as the one that is kept with a user. Those
    /// of the first language when it is not there.
    pub fn words(&self, language: &str) -> Words {
        self.at(negotiate::find(language, &self.names()))
    }

    /// The words for a header `Accept-Language`.
    pub fn accepted(&self, header: &str) -> Words {
        self.at(negotiate::choose(header, &self.names()))
    }

    pub(crate) fn find(&self, language: &str) -> Option<Words> {
        negotiate::find(language, &self.names()).map(|at| self.at(Some(at)))
    }

    fn at(&self, place: Option<usize>) -> Words {
        Words {
            languages: self.clone(),
            place: place.unwrap_or(0),
        }
    }
}

/// The messages in the language of one reader. Use it as an argument of a route.
#[derive(Clone)]
pub struct Words {
    languages: Languages,
    place: usize,
}

impl fmt::Debug for Words {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("Words")
            .field(&self.language())
            .finish()
    }
}

impl Words {
    fn own(&self) -> &Language {
        // The place comes from the list itself.
        self.languages
            .0
            .get(self.place)
            .unwrap_or(&self.languages.0[0])
    }

    /// The name of the language, for `<html lang="...">`.
    pub fn language(&self) -> &str {
        &self.own().name
    }

    /// A message without values. Its name, when there is no such message.
    pub fn say(&self, message: &str) -> String {
        self.text::<&str, &str>(message, [])
    }

    /// A message with values: `words.text("basket", [("count", 3)])`. Write
    /// `Value::from(...)` for values of different types.
    pub fn text<K: Into<String>, V: Into<Value>>(
        &self,
        message: &str,
        values: impl IntoIterator<Item = (K, V)>,
    ) -> String {
        self.find(message, values).unwrap_or_else(|| {
            tracing::warn!(
                message,
                language = self.language(),
                "there is no such message"
            );
            message.to_owned()
        })
    }

    /// `name` or `name.attribute`, when it is there.
    pub(crate) fn find<K: Into<String>, V: Into<Value>>(
        &self,
        message: &str,
        values: impl IntoIterator<Item = (K, V)>,
    ) -> Option<String> {
        let bundle = &self.own().bundle;
        let (name, attribute) = match message.split_once('.') {
            Some((name, attribute)) => (name, Some(attribute)),
            None => (message, None),
        };
        let found = bundle.get_message(name)?;
        let pattern = match attribute {
            Some(attribute) => found.get_attribute(attribute)?.value(),
            None => found.value()?,
        };
        let mut arguments = FluentArgs::new();
        for (name, value) in values {
            arguments.set(name.into(), value.into().0);
        }
        let mut errors = Vec::new();
        let text = bundle.format_pattern(pattern, Some(&arguments), &mut errors);
        if let Some(error) = errors.first() {
            tracing::warn!(message, language = self.language(), %error, "a message misses a value");
        }
        Some(text.into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENGLISH: &str = "hello = Hello, { $name }!\nthings = { $count ->\n    [one] One thing\n   *[other] { $count } things\n}\n";
    const DANISH: &str = "hello = Hej, { $name }!\nthings = { $count ->\n    [one] Én ting\n   *[other] { $count } ting\n}\n";

    #[test]
    fn a_reader_gets_the_language_that_was_asked_for() {
        let languages = Languages::new([("en", ENGLISH), ("da", DANISH)]).unwrap();
        let danish = languages.accepted("da-DK,en;q=0.5");
        assert_eq!(danish.language(), "da");
        assert_eq!(danish.text("hello", [("name", "Ada")]), "Hej, Ada!");
        assert_eq!(danish.text("things", [("count", 1)]), "Én ting");
        assert_eq!(danish.text("things", [("count", 3)]), "3 ting");
        assert_eq!(
            languages.words("fr").text("things", [("count", 1)]),
            "One thing"
        );
        assert_eq!(danish.say("nothing-like-it"), "nothing-like-it");
    }

    #[test]
    fn mistakes_are_found_when_the_application_starts() {
        let wrong = |languages: &[(&str, &str)]| {
            Languages::new(languages.iter().copied())
                .unwrap_err()
                .to_string()
        };
        assert_eq!(
            wrong(&[("en", ENGLISH), ("da", "hello = Hej!\n")]),
            "the language `da` has no message for: things"
        );
        assert!(
            wrong(&[("en", "ok = Fine\nbad = { $x\n")]).contains("`en` have a mistake at line ")
        );
        assert!(wrong(&[("not a language", "")]).contains("is not the name of a language"));
        assert_eq!(
            wrong(&[("da", ""), ("DA", "")]),
            "the language `DA` is there twice"
        );
        assert_eq!(wrong(&[]), "name at least one language");
    }

    #[test]
    fn a_common_message_can_be_changed_in_one_language() {
        let languages = Languages::new([("en", ""), ("da", "field-required = skal du skrive\n")]);
        let languages = languages.unwrap();
        assert_eq!(
            languages.words("da").say("field-required"),
            "skal du skrive"
        );
        assert_eq!(languages.words("en").say("field-required"), "is required");
        // Polish is not among the common ones, so the application has to say it.
        let missing = Languages::new([("en", "field-required = is needed\n"), ("pl", "")]);
        assert!(missing
            .unwrap_err()
            .to_string()
            .contains("`pl` has no message for: field-required"));
    }

    #[test]
    fn the_common_languages_have_the_same_messages() {
        let ours = entries(&parse("en", common::ENGLISH).unwrap());
        for (name, text) in common::ALL {
            let theirs = entries(&parse(name, text).unwrap());
            assert_eq!(ours, theirs, "{name}");
        }
    }
}
