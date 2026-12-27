use std::{
    fs, io,
    path::{Path, PathBuf},
};

use crate::model::{ModuleNode, SourceFile};
pub(crate) fn collect_files(
    directory: &Path,
    module_path: &mut Vec<String>,
    node: &mut ModuleNode,
) -> io::Result<()> {
    let mut entries = fs::read_dir(directory)?.collect::<Result<Vec<_>, io::Error>>()?;
    entries.sort_by_key(|entry| entry.file_name());

    for entry in entries {
        let path = entry.path();
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            let name = entry.file_name().to_string_lossy().to_string();
            if is_valid_module_name(&name) {
                collect_files(
                    &path,
                    &mut module_path_with(&*module_path, &name),
                    node.children.entry(name).or_default(),
                )?;
            }
            continue;
        }
        if !file_type.is_file() || path.extension().and_then(|value| value.to_str()) != Some("rs") {
            continue;
        }
        let stem = path
            .file_stem()
            .and_then(|value| value.to_str())
            .unwrap_or_default();
        if matches!(stem, "main" | "lib" | "mod") {
            continue;
        }
        let module_name = sanitize_ident(stem);
        if node.files.insert(module_name.clone(), path).is_some() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "duplicate Scafra module `{module_name}` in {}",
                    directory.display()
                ),
            ));
        }
    }
    Ok(())
}

pub(crate) fn collect_source_files(
    directory: &Path,
    module_path: &mut Vec<String>,
    manifest_dir: &Path,
    files: &mut Vec<SourceFile>,
) -> io::Result<()> {
    let mut entries = fs::read_dir(directory)?.collect::<Result<Vec<_>, io::Error>>()?;
    entries.sort_by_key(|entry| entry.file_name());

    for entry in entries {
        let path = entry.path();
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            let name = entry.file_name().to_string_lossy().to_string();
            let own = path.join("mod.rs");
            if own.is_file() {
                // The developer wrote the module, and declares what is in it.
                let path = module_path
                    .iter()
                    .chain(std::iter::once(&name))
                    .map(|segment| sanitize_ident(segment))
                    .collect();
                collect_declared(
                    vec![(path, directory.to_owned(), Some(own))],
                    manifest_dir,
                    false,
                    files,
                )?;
            } else if is_valid_module_name(&name) {
                module_path.push(name);
                collect_source_files(&path, module_path, manifest_dir, files)?;
                module_path.pop();
            }
            continue;
        }
        if !file_type.is_file() || path.extension().and_then(|value| value.to_str()) != Some("rs") {
            continue;
        }
        let stem = path
            .file_stem()
            .and_then(|value| value.to_str())
            .unwrap_or_default();
        if matches!(stem, "main" | "lib" | "mod") {
            continue;
        }
        let module_path = module_path
            .iter()
            .map(|segment| sanitize_ident(segment))
            .chain(std::iter::once(sanitize_ident(stem)))
            .collect();
        files.push(read_source(&path, module_path, manifest_dir)?);
    }
    Ok(())
}

fn read_source(
    path: &Path,
    module_path: Vec<String>,
    manifest_dir: &Path,
) -> io::Result<SourceFile> {
    let source = fs::read_to_string(path)?;
    let syntax = syn::parse_file(&source).map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("could not parse Scafra source {}: {error}", path.display()),
        )
    })?;
    Ok(SourceFile {
        module_path,
        // `/` on every system, as in the other places that name a source.
        source_label: path
            .strip_prefix(manifest_dir)
            .unwrap_or(path)
            .components()
            .map(|part| part.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/"),
        syntax,
    })
}

/// Reads the crate root and every module it declares with `mod name;`. The
/// modules with `#[cfg(test)]` are left out unless `tests` asks for them.
pub(crate) fn collect_module_files(
    root: &Path,
    manifest_dir: &Path,
    tests: bool,
    files: &mut Vec<SourceFile>,
) -> io::Result<()> {
    if !root.is_file() {
        return Ok(());
    }
    let directory = root.parent().unwrap_or(manifest_dir).to_owned();
    let source = read_source(root, Vec::new(), manifest_dir)?;
    let mut pending = Vec::new();
    declared_modules(&source.syntax.items, &directory, &[], tests, &mut pending);
    files.push(source);
    collect_declared(pending, manifest_dir, tests, files)
}

fn collect_declared(
    mut pending: Vec<DeclaredModule>,
    manifest_dir: &Path,
    tests: bool,
    files: &mut Vec<SourceFile>,
) -> io::Result<()> {
    while let Some((module_path, directory, explicit)) = pending.pop() {
        let Some(name) = module_path.last() else {
            continue;
        };
        let nested = directory.join(name);
        let candidates = match explicit {
            Some(path) => vec![path],
            None => vec![directory.join(format!("{name}.rs")), nested.join("mod.rs")],
        };
        // A missing file is reported by the compiler with a better message.
        let Some(path) = candidates.into_iter().find(|path| path.is_file()) else {
            continue;
        };
        let source = read_source(&path, module_path.clone(), manifest_dir)?;
        declared_modules(
            &source.syntax.items,
            &nested,
            &module_path,
            tests,
            &mut pending,
        );
        files.push(source);
    }
    Ok(())
}

type DeclaredModule = (Vec<String>, PathBuf, Option<PathBuf>);

fn declared_modules(
    items: &[syn::Item],
    directory: &Path,
    module_path: &[String],
    tests: bool,
    pending: &mut Vec<DeclaredModule>,
) {
    for item in items {
        let syn::Item::Mod(item) = item else {
            continue;
        };
        if !tests && crate::types::has_cfg_test(&item.attrs) {
            continue;
        }
        let name = item.ident.to_string();
        let mut path = module_path.to_vec();
        path.push(name.clone());
        match &item.content {
            Some((_, items)) => {
                declared_modules(items, &directory.join(&name), &path, tests, pending);
            }
            None => {
                let explicit = item
                    .attrs
                    .iter()
                    .find_map(|attribute| match &attribute.meta {
                        syn::Meta::NameValue(meta) if meta.path.is_ident("path") => {
                            match &meta.value {
                                syn::Expr::Lit(syn::ExprLit {
                                    lit: syn::Lit::Str(value),
                                    ..
                                }) => Some(directory.join(value.value())),
                                _ => None,
                            }
                        }
                        _ => None,
                    });
                pending.push((path, directory.to_owned(), explicit));
            }
        }
    }
}

fn module_path_with(path: &[String], child: &str) -> Vec<String> {
    let mut result = path.to_owned();
    result.push(child.to_owned());
    result
}

pub(crate) fn is_valid_module_name(name: &str) -> bool {
    !name.starts_with('.') && name != "target"
}

pub(crate) fn sanitize_ident(value: &str) -> String {
    let mut result = value
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || character == '_' {
                character
            } else {
                '_'
            }
        })
        .collect::<String>();
    if result.is_empty() {
        result.push_str("module");
    }
    if result
        .chars()
        .next()
        .is_some_and(|character| character.is_ascii_digit())
    {
        result.insert(0, '_');
    }
    result
}
