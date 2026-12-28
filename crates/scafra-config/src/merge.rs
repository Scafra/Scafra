use crate::errors::ConfigError;
use std::collections::BTreeMap;
pub(crate) const SOURCE_EXTENSIONS: [&str; 4] = ["yaml", "yml", "toml", "properties"];

pub(crate) fn validate_profile(profile: Option<&str>) -> Result<(), ConfigError> {
    match profile {
        Some(profiles) => profile_names(profiles).try_for_each(validate_profile_name),
        None => Ok(()),
    }
}

/// `prod,eu` selects two profiles. Later ones win.
pub(crate) fn profile_names(profiles: &str) -> impl Iterator<Item = &str> {
    profiles.split(',').map(str::trim)
}

fn validate_profile_name(profile: &str) -> Result<(), ConfigError> {
    if profile.is_empty()
        || profile == "."
        || profile == ".."
        || profile.contains("..")
        || profile.contains('/')
        || profile.contains('\\')
        || profile.chars().any(|character| {
            character.is_control()
                || !(character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.'))
        })
    {
        return Err(ConfigError::InvalidProfile);
    }
    Ok(())
}

pub(crate) fn parse_yaml(path: &str, source: &str) -> Result<serde_yaml::Value, ConfigError> {
    serde_yaml::from_str(source).map_err(|error| {
        if let Some(duplicate) = duplicate_yaml_key(&error, source) {
            return ConfigError::Parse {
                path: path.to_owned(),
                kind: "YAML",
                location: duplicate,
                message: "a key appears twice in the same section",
            };
        }
        ConfigError::Parse {
            path: path.to_owned(),
            kind: "YAML",
            location: error
                .location()
                .map(|location| format!(" at line {}", location.line()))
                .unwrap_or_default(),
            message: "invalid syntax",
        }
    })
}

/// The YAML parser reports a repeated key at the start of its section, which
/// is line 1 for a key at the top. This finds the line of the second entry.
/// The rest of the parser's message is left out, as it can repeat a value.
fn duplicate_yaml_key(error: &serde_yaml::Error, source: &str) -> Option<String> {
    const MARKER: &str = "duplicate entry with key ";
    let rendered = error.to_string();
    let (_, rest) = rendered.split_once(MARKER)?;
    let key = rest
        .strip_prefix('"')?
        .split_once('"')
        .map(|(key, _)| key)
        .filter(|key| {
            key.chars().all(|character| {
                character.is_ascii_alphanumeric() || matches!(character, '_' | '-' | '.')
            })
        })?;
    let start = error.location()?;
    let indent = start.column().saturating_sub(1);
    let line = source
        .lines()
        .enumerate()
        .skip(start.line().saturating_sub(1))
        .filter(|(_, line)| {
            line.len() - line.trim_start_matches(' ').len() == indent
                && yaml_line_key(line) == Some(key)
        })
        .nth(1)
        .map_or(start.line(), |(index, _)| index + 1);
    Some(format!(" at line {line} (`{key}`)"))
}

/// The key of a block mapping line such as `  port: 8080`.
fn yaml_line_key(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    if trimmed.starts_with('#') || trimmed.starts_with('-') {
        return None;
    }
    let (key, _) = trimmed.split_once(':')?;
    let key = key.trim_end();
    let unquoted = key
        .strip_prefix('"')
        .and_then(|key| key.strip_suffix('"'))
        .or_else(|| {
            key.strip_prefix('\'')
                .and_then(|key| key.strip_suffix('\''))
        })
        .unwrap_or(key);
    (!unquoted.is_empty()).then_some(unquoted)
}

/// The line in a file that sets `key`, such as `server.port`. Block YAML,
/// TOML tables and properties are understood; for anything else, such as a
/// YAML flow mapping, the answer is `None`.
pub(crate) fn line_of_key(path: &str, source: &str, key: &str) -> Option<usize> {
    let lines = source
        .lines()
        .enumerate()
        .map(|(index, line)| (index + 1, line));
    if path.ends_with(".properties") {
        return lines
            .filter(|(_, line)| !line.trim_start().starts_with(['#', '!']))
            .find(|(_, line)| {
                line.split_once(['=', ':'])
                    .is_some_and(|(name, _)| name.trim() == key)
            })
            .map(|(number, _)| number);
    }
    if path.ends_with(".toml") {
        let mut table = String::new();
        for (number, line) in lines {
            let trimmed = line.trim();
            if let Some(header) = trimmed
                .strip_prefix('[')
                .and_then(|rest| rest.strip_suffix(']'))
            {
                table = header.trim().to_owned();
                continue;
            }
            let Some((name, _)) = trimmed.split_once('=') else {
                continue;
            };
            let name = name.trim().trim_matches('"');
            let full = if table.is_empty() {
                name.to_owned()
            } else {
                format!("{table}.{name}")
            };
            if full == key {
                return Some(number);
            }
        }
        return None;
    }
    let mut sections: Vec<(usize, &str)> = Vec::new();
    for (number, line) in lines {
        let Some(name) = yaml_line_key(line) else {
            continue;
        };
        let indent = line.len() - line.trim_start().len();
        while sections.last().is_some_and(|(depth, _)| *depth >= indent) {
            sections.pop();
        }
        sections.push((indent, name));
        let mut parts = sections.iter().map(|(_, name)| *name);
        if key.split('.').eq(&mut parts) {
            return Some(number);
        }
    }
    None
}

/// An empty document, or an empty section such as `server:`, has no values.
/// YAML reads both as null, which would otherwise replace the section and the
/// values from earlier sources. `schema` holds the defaults: a null still
/// clears a value whose default is not a section, such as an optional one.
pub(crate) fn drop_empty_sections(document: &mut serde_yaml::Value, schema: &serde_yaml::Value) {
    if document.is_null() {
        *document = serde_yaml::Value::Mapping(serde_yaml::Mapping::new());
        return;
    }
    drop_empty_children(document, schema);
}

fn drop_empty_children(document: &mut serde_yaml::Value, schema: &serde_yaml::Value) {
    let Some(mapping) = document.as_mapping_mut() else {
        return;
    };
    mapping.retain(|key, value| {
        let section = schema.get(key);
        if value.is_null() {
            return !section.is_some_and(serde_yaml::Value::is_mapping);
        }
        if let Some(section) = section {
            drop_empty_children(value, section);
        }
        true
    });
}

/// Reads TOML into the same tree as YAML, so every later rule applies to both.
pub(crate) fn parse_toml(path: &str, source: &str) -> Result<serde_yaml::Value, ConfigError> {
    fn convert(value: toml::Value) -> serde_yaml::Value {
        match value {
            toml::Value::String(text) => text.into(),
            toml::Value::Integer(number) => number.into(),
            toml::Value::Float(number) => number.into(),
            toml::Value::Boolean(flag) => flag.into(),
            toml::Value::Datetime(time) => time.to_string().into(),
            toml::Value::Array(items) => items.into_iter().map(convert).collect(),
            toml::Value::Table(table) => serde_yaml::Value::Mapping(
                table
                    .into_iter()
                    .map(|(key, value)| (key.into(), convert(value)))
                    .collect(),
            ),
        }
    }
    let table = source.parse::<toml::Table>().map_err(|error| {
        let line = error
            .span()
            .and_then(|span| source.get(..span.start))
            .map(|before| before.matches('\n').count() + 1);
        ConfigError::Parse {
            path: path.to_owned(),
            kind: "TOML",
            location: line.map_or_else(String::new, |line| format!(" at line {line}")),
            message: "invalid syntax",
        }
    })?;
    Ok(convert(toml::Value::Table(table)))
}

pub(crate) fn merge_properties(
    target: &mut serde_yaml::Value,
    origins: &mut BTreeMap<String, String>,
    path: &str,
    source: &str,
    framework_configuration: bool,
) -> Result<(), ConfigError> {
    for (line_index, line) in source.lines().enumerate() {
        let line_number = line_index + 1;
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('!') {
            continue;
        }

        let Some(separator) = trimmed.find(['=', ':']) else {
            return Err(property_parse_error(
                path,
                line_number,
                "expected key/value separator",
            ));
        };
        let key = trimmed[..separator].trim();
        if key.is_empty()
            || config_path_parts(key, framework_configuration)
                .iter()
                .any(|part| part.trim().is_empty())
        {
            return Err(property_parse_error(
                path,
                line_number,
                "invalid dotted key",
            ));
        }
        let value = parse_leaf_value(trimmed[separator + 1..].trim());
        set_path(
            target,
            key,
            value,
            path,
            Some(line_number),
            origins,
            framework_configuration,
        )?;
    }
    Ok(())
}

fn property_parse_error(path: &str, line: usize, message: &'static str) -> ConfigError {
    ConfigError::Parse {
        path: path.to_owned(),
        kind: "properties",
        location: format!(" at line {line}"),
        message,
    }
}

/// Parses scalar and sequence leaves. Objects must use dotted keys so
/// namespace and capability validation can inspect their complete paths.
pub(crate) fn parse_leaf_value(value: &str) -> serde_yaml::Value {
    match serde_yaml::from_str::<serde_yaml::Value>(value) {
        Ok(value) if !value.is_mapping() => value,
        _ => serde_yaml::Value::String(value.to_owned()),
    }
}

pub(crate) fn merge_yaml(
    target: &mut serde_yaml::Value,
    source: serde_yaml::Value,
    path: &str,
    source_name: &str,
    origins: &mut BTreeMap<String, String>,
) -> Result<(), ConfigError> {
    match source {
        serde_yaml::Value::Mapping(source_mapping) => {
            if !target.is_mapping() && !target.is_null() {
                return Err(structural_conflict(path, source_name, None));
            }
            if target.is_null() {
                *target = serde_yaml::Value::Mapping(serde_yaml::Mapping::new());
            }
            let target_mapping = target
                .as_mapping_mut()
                .expect("a non-null target is a mapping here");
            for (key, value) in source_mapping {
                let child_path = append_path(path, &key);
                if let Some(existing) = target_mapping.get_mut(&key) {
                    merge_yaml(existing, value, &child_path, source_name, origins)?;
                } else {
                    target_mapping.insert(key, value.clone());
                    record_origins(&value, &child_path, source_name, origins);
                }
            }
            Ok(())
        }
        value => {
            if target.is_mapping() && !value.is_null() {
                return Err(structural_conflict(path, source_name, None));
            }
            *target = value;
            if !path.is_empty() {
                origins.insert(path.to_owned(), source_name.to_owned());
            }
            Ok(())
        }
    }
}

pub(crate) fn set_path(
    target: &mut serde_yaml::Value,
    path: &str,
    value: serde_yaml::Value,
    source: &str,
    line: Option<usize>,
    origins: &mut BTreeMap<String, String>,
    framework_configuration: bool,
) -> Result<(), ConfigError> {
    let parts = config_path_parts(path, framework_configuration);
    if parts.is_empty() || parts.iter().any(|part| part.is_empty()) {
        return Err(ConfigError::InvalidValue {
            path: path.to_owned(),
            source_kind: source.to_owned(),
        });
    }
    set_path_parts(target, &parts, value, path, source, line, origins)
}

/// A scheduled task name is a literal map key. The final segment identifies
/// its typed property; dots inside the name must not create nested objects.
pub(crate) fn config_path_parts(path: &str, framework_configuration: bool) -> Vec<&str> {
    if let Some(task_path) = path
        .strip_prefix("scheduler.tasks.")
        .filter(|_| framework_configuration)
    {
        if let Some((name, field)) = task_path.rsplit_once('.') {
            return vec!["scheduler", "tasks", name, field];
        }
    }
    path.split('.').collect()
}

fn set_path_parts(
    target: &mut serde_yaml::Value,
    parts: &[&str],
    value: serde_yaml::Value,
    full_path: &str,
    source: &str,
    line: Option<usize>,
    origins: &mut BTreeMap<String, String>,
) -> Result<(), ConfigError> {
    let mapping = target
        .as_mapping_mut()
        .ok_or_else(|| structural_conflict(full_path, source, line))?;
    let key = serde_yaml::Value::String(parts[0].to_owned());

    if parts.len() == 1 {
        if let Some(existing) = mapping.get_mut(&key) {
            if existing.is_mapping() && !value.is_null() {
                return Err(structural_conflict(full_path, source, line));
            }
            *existing = value;
        } else {
            mapping.insert(key, value);
        }
        origins.insert(full_path.to_owned(), source.to_owned());
        return Ok(());
    }

    let child_path = parts[..2.min(parts.len())].join(".");
    let child = mapping
        .entry(key)
        .or_insert_with(|| serde_yaml::Value::Mapping(serde_yaml::Mapping::new()));
    if !child.is_mapping() {
        return Err(structural_conflict(&child_path, source, line));
    }
    set_path_parts(child, &parts[1..], value, full_path, source, line, origins)
}

fn record_origins(
    value: &serde_yaml::Value,
    path: &str,
    source: &str,
    origins: &mut BTreeMap<String, String>,
) {
    if let serde_yaml::Value::Mapping(mapping) = value {
        if mapping.is_empty() {
            origins.insert(path.to_owned(), source.to_owned());
        }
        for (key, value) in mapping {
            let child_path = append_path(path, key);
            record_origins(value, &child_path, source, origins);
        }
    } else if !path.is_empty() {
        origins.insert(path.to_owned(), source.to_owned());
    }
}

fn append_path(prefix: &str, key: &serde_yaml::Value) -> String {
    let key = key.as_str().unwrap_or("<non-string-key>");
    if prefix.is_empty() {
        key.to_owned()
    } else {
        format!("{prefix}.{key}")
    }
}

fn structural_conflict(path: &str, source: &str, line: Option<usize>) -> ConfigError {
    ConfigError::StructuralConflict {
        path: path.to_owned(),
        source_kind: source.to_owned(),
        location: line
            .map(|line| format!(" at line {line}"))
            .unwrap_or_default(),
    }
}

pub(crate) fn decode_error(
    error: serde_yaml::Error,
    origins: &BTreeMap<String, String>,
) -> ConfigError {
    let rendered = error.to_string();
    let path = origins
        .keys()
        .filter(|path| rendered.contains(path.as_str()))
        .max_by_key(|path| path.len())
        .cloned()
        .or_else(|| {
            (origins.len() == 1)
                .then(|| origins.keys().next().cloned())
                .flatten()
        });
    let location = match path {
        Some(path) => match origins.get(&path) {
            Some(source) => format!(" at `{path}` from `{source}`: invalid value"),
            None => format!(" at `{path}`: invalid value"),
        },
        None if origins.is_empty() => ": invalid value".to_owned(),
        None => {
            let candidates = origins
                .iter()
                .map(|(path, source)| format!("`{path}` from `{source}`"))
                .collect::<Vec<_>>()
                .join(", ");
            format!(" at one of {candidates}: invalid value")
        }
    };
    ConfigError::Decode { location }
}
