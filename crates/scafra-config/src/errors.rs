use std::{fmt, io};

/// Why the configuration cannot be used.
#[derive(thiserror::Error)]
#[non_exhaustive]
pub enum ConfigError {
    /// A file cannot be read.
    #[error("could not read configuration file `{path}`: {source}")]
    Read {
        /// The file.
        path: String,
        /// What the system said.
        #[source]
        source: io::Error,
    },

    /// A file is not written correctly.
    #[error("could not parse {kind} configuration file `{path}`{location}: {message}")]
    Parse {
        /// The file.
        path: String,
        /// Such as `YAML`.
        kind: &'static str,
        /// The line and the column.
        location: String,
        /// What is wrong.
        message: &'static str,
    },

    /// The defaults cannot be written down.
    #[error("could not serialize configuration defaults")]
    Serialize,

    /// A value has the wrong type.
    #[error("could not decode merged Scafra configuration{location}")]
    Decode {
        /// The key, and where the value comes from.
        location: String,
    },

    /// Every value that could not be read. Values are never included.
    #[error("{}", render_problems(.0))]
    Problems(Vec<ConfigProblem>),

    /// A value has the wrong type.
    #[error("invalid configuration value for `{path}` from {source_kind}")]
    InvalidValue {
        /// The key.
        path: String,
        /// Where the value comes from.
        source_kind: String,
    },

    /// A key is a value in one place and a section in another.
    #[error("configuration structure conflict at `{path}` from {source_kind}{location}")]
    StructuralConflict {
        /// The key.
        path: String,
        /// Where the second one comes from.
        source_kind: String,
        /// The line and the column.
        location: String,
    },

    /// The name of the profile has characters that are not allowed.
    #[error("invalid configuration profile")]
    InvalidProfile,

    /// A value breaks a rule.
    #[error("configuration validation failed")]
    Validation(String),
}

/// One key that is missing or has the wrong type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigProblem {
    /// The key.
    pub key: String,
    /// The file or `environment` that set the key. `None` when nothing did.
    /// A file ends in `:line` when the key was found on that line.
    pub source: Option<String>,
    /// What the key accepts, for example `u16`.
    pub expected: String,
}

impl fmt::Display for ConfigProblem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.source {
            Some(source) => write!(
                formatter,
                "`{}` from `{source}`: expected {}",
                self.key, self.expected
            ),
            None => write!(
                formatter,
                "`{}` is missing: expected {}",
                self.key, self.expected
            ),
        }
    }
}

fn render_problems(problems: &[ConfigProblem]) -> String {
    let lines = problems
        .iter()
        .map(|problem| format!("\n  {problem}"))
        .collect::<String>();
    format!(
        "{} configuration value(s) could not be read:{lines}",
        problems.len()
    )
}

impl ConfigError {
    /// Lines that are safe to show to an operator: keys, sources and expected
    /// types, but never configured values.
    pub fn report(&self) -> Vec<String> {
        match self {
            Self::Problems(problems) => problems.iter().map(ToString::to_string).collect(),
            Self::Validation(details) if !details.is_empty() => {
                details.lines().map(str::to_owned).collect()
            }
            other => vec![other.to_string()],
        }
    }

    /// Returns validator-approved field and reason details, if available.
    ///
    /// Arbitrary validator errors are omitted by default. Implementations of
    /// [`crate::Config::validation_details`] should only provide details that
    /// do not contain configured values.
    pub fn validation_details(&self) -> Option<&str> {
        match self {
            Self::Validation(details) if !details.is_empty() => Some(details),
            _ => None,
        }
    }
}

impl fmt::Debug for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read { path, source } => f
                .debug_struct("Read")
                .field("path", path)
                .field("source", source)
                .finish(),
            Self::Parse {
                path,
                kind,
                location,
                message,
            } => f
                .debug_struct("Parse")
                .field("path", path)
                .field("kind", kind)
                .field("location", location)
                .field("message", message)
                .finish(),
            Self::Serialize => f.write_str("Serialize"),
            Self::Decode { location } => f
                .debug_struct("Decode")
                .field("location", location)
                .finish(),
            Self::Problems(problems) => f.debug_tuple("Problems").field(problems).finish(),
            Self::InvalidValue { path, source_kind } => f
                .debug_struct("InvalidValue")
                .field("path", path)
                .field("source_kind", source_kind)
                .finish(),
            Self::StructuralConflict {
                path,
                source_kind,
                location,
            } => f
                .debug_struct("StructuralConflict")
                .field("path", path)
                .field("source_kind", source_kind)
                .field("location", location)
                .finish(),
            Self::InvalidProfile => f.write_str("InvalidProfile"),
            Self::Validation(_) => f.write_str("Validation"),
        }
    }
}
