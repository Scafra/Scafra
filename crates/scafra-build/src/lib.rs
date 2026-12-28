//! Build-script support for Scafra's convention-based source layout.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

mod boundaries;
mod build_info;
mod codes;
mod compat;
mod compose;
mod conditions;
mod discovery;
mod explain;
mod extensions;
mod generics;
mod graph;
mod libraries;
mod link;
mod manifest;
mod model;
mod options;
mod parser;
mod renderer;
mod routes;
mod test_arguments;
mod types;

#[doc(hidden)]
pub use codes::with_code;
pub use conditions::CfgAnswers;
#[doc(hidden)]
pub use options::{
    ClientOptions, ComponentOptions, ComponentScope, Condition, EventOptions, JobOptions,
    MessageOptions, RepositoryOptions, ScheduledOptions, ToolOptions,
};
#[doc(hidden)]
pub use parser::{is_injected_argument, is_injected_in_route, is_state_field};

pub use extensions::{
    run_extensions, BuildContext, BuildExtension, BuildExtensionError, BuildOutput,
    BuildOutputError, BuildPipelineError,
};

#[cfg(test)]
pub(crate) use discovery::sanitize_ident;
pub(crate) use discovery::{collect_files, collect_module_files, collect_source_files};
#[cfg(test)]
pub(crate) use graph::graph_order;
pub(crate) use model::ModuleNode;
#[cfg(test)]
pub(crate) use model::{GraphEdge, SourceFile};
#[cfg(test)]
pub(crate) use parser::parse_graph;
pub(crate) use parser::{parse_graph_with, ParseOptions};
#[cfg(test)]
pub(crate) use renderer::render_graph;
pub(crate) use renderer::{render_graph_with, render_node, RenderOptions};

const GENERATED_MODULES_PATH: &str = "scafra_modules.rs";

/// Discovers Rust files below `source_root` and writes module declarations to
/// `$OUT_DIR/scafra_modules.rs`.
pub fn discover(source_root: impl AsRef<Path>) -> io::Result<()> {
    let context = current_build_context(source_root)?;
    let generated = render_modules(context.source_root())?;
    fs::write(context.output_dir().join(GENERATED_MODULES_PATH), generated)
}

/// Discovers source modules and emits an opt-in, typed application graph.
pub fn discover_graph(source_root: impl AsRef<Path>) -> io::Result<()> {
    let context = current_build_context(source_root)?;
    let generated = render_graph_source(context.source_root(), context.manifest_dir())?;
    fs::write(context.output_dir().join(GENERATED_MODULES_PATH), generated)
}

/// Renders the typed graph for an application source tree. This is also used
/// by `#[scafra::main]` so ordinary applications do not need a build script.
pub fn render_application_graph(
    source_root: impl AsRef<Path>,
    manifest_dir: impl AsRef<Path>,
) -> io::Result<String> {
    let mut files = Vec::new();
    if source_root.as_ref().exists() {
        collect_source_files(
            source_root.as_ref(),
            &mut Vec::new(),
            manifest_dir.as_ref(),
            false,
            &mut files,
        )?;
    }
    let mut generated = String::new();
    render_files(
        &files,
        &[],
        &[],
        ParseOptions {
            skip_private: true,
            ..ParseOptions::default()
        },
        &RenderOptions::default(),
        &mut generated,
    )?;
    Ok(generated)
}

#[doc(hidden)]
pub use libraries::library_modules;

/// What `#[scafra::main]` knows about the application.
#[derive(Debug, Clone, Default)]
pub struct ApplicationSource {
    /// The directory of `Cargo.toml`.
    pub manifest_dir: PathBuf,
    /// The file that contains `main`, normally `src/main.rs`.
    pub root_file: PathBuf,
    /// Component lists exported by libraries with `scafra::module!()`.
    pub modules: Vec<String>,
    /// `main` keeps running its own body instead of a web server.
    pub worker: bool,
    /// Path of a `fn(Router) -> Router` around the whole application.
    pub layer: Option<String>,
    /// Which of [`cfg_predicates`] hold.
    pub cfg: CfgAnswers,
}

/// Components that Scafra itself offers. Each is a default: it is only
/// constructed when the application needs it, and any provider of the same
/// type in the application replaces it.
const BUILT_IN: &str = "scafra-module-2
node ; bean ; ::scafra::data::default_pool ; ::scafra::data::DefaultPool ; ::scafra::data::default_pool ; fallible async default clone context ; - ;  ; scafra/data
node ; bean ; ::scafra::data::default_db ; ::scafra::data::Db ; ::scafra::data::default_db ; fallible async default clone context managed ; - ;  ; scafra/data
dep ; ::scafra::data::DefaultPool ; owned
node ; bean ; ::scafra::data::default_databases ; ::scafra::data::Databases ; ::scafra::data::default_databases ; async default clone context managed ; - ;  ; scafra/data
node ; bean ; ::scafra::extension::default_extension ; ::scafra::extension::Extension ; ::scafra::extension::default_extension ; async default clone context ; - ;  ; scafra/extension
node ; bean ; ::scafra::events::default_events ; ::scafra::events::Events ; ::scafra::events::default_events ; async default clone context ; - ;  ; scafra/events
dep ; ::scafra::tasks::Tasks ; owned
node ; bean ; ::scafra::clock::default_clock ; ::scafra::clock::Clock ; ::scafra::clock::default_clock ; async default clone context ; - ;  ; scafra/clock
node ; bean ; ::scafra::measure::default_meter ; ::scafra::measure::Meter ; ::scafra::measure::default_meter ; async default clone context ; - ;  ; scafra/measure
node ; bean ; ::scafra::jobs::default_jobs ; ::scafra::jobs::Jobs ; ::scafra::jobs::default_jobs ; fallible async default clone managed context ; - ;  ; scafra/jobs
dep ; ::scafra::clock::Clock ; owned
node ; bean ; ::scafra::jobs::default_lock ; dyn ::scafra::jobs::JobLock ; ::scafra::jobs::default_lock ; fallible async default arc context ; - ;  ; scafra/jobs
dep ; ::scafra::data::Db ; owned
node ; bean ; ::scafra::queue::default_queue ; ::scafra::queue::JobQueue ; ::scafra::queue::default_queue ; fallible async default clone managed context ; - ;  ; scafra/queue
dep ; ::scafra::data::Db ; owned
dep ; ::scafra::clock::Clock ; owned
node ; bean ; ::scafra::security::default_audit ; ::scafra::security::Audit ; ::scafra::security::default_audit ; async default clone context ; - ;  ; scafra/security
node ; bean ; ::scafra::security::default_passwords ; ::scafra::security::Passwords ; ::scafra::security::default_passwords ; fallible async default clone context ; - ;  ; scafra/security
node ; bean ; ::scafra::tasks::default_tasks ; ::scafra::tasks::Tasks ; ::scafra::tasks::default_tasks ; async default clone managed context ; - ;  ; scafra/tasks
";

fn application_files(root_file: &Path, manifest_dir: &Path) -> io::Result<Vec<model::SourceFile>> {
    let mut files = Vec::new();
    collect_module_files(root_file, manifest_dir, false, &mut files)?;
    let source_root = manifest_dir.join("src").join("main");
    if source_root.exists() {
        collect_source_files(
            &source_root,
            &mut Vec::new(),
            manifest_dir,
            false,
            &mut files,
        )?;
    }
    Ok(files)
}

/// The conditions of every `#[cfg(...)]` on an item of the program.
#[doc(hidden)]
pub fn cfg_predicates(root_file: &Path, manifest_dir: &Path) -> io::Result<Vec<String>> {
    let mut predicates = conditions::predicates(&application_files(root_file, manifest_dir)?);
    let tests = test_arguments::files(root_file, manifest_dir)?;
    if test_arguments::exist(&tests) {
        predicates.extend(conditions::predicates(&tests));
        predicates.push(test_arguments::CONDITION.to_owned());
        predicates.sort();
        predicates.dedup();
    }
    Ok(predicates)
}

/// Renders the graph and startup code of one application.
pub fn render_application(source: &ApplicationSource) -> io::Result<String> {
    let mut files = application_files(&source.root_file, &source.manifest_dir)?;
    conditions::remove_unselected(&mut files, &source.cfg);
    let mut libraries = Vec::new();
    for text in std::iter::once(BUILT_IN).chain(source.modules.iter().map(String::as_str)) {
        libraries.push(manifest::parse_manifest(text).map_err(invalid_data)?);
    }
    let mut tests = Vec::new();
    if source.cfg.get(test_arguments::CONDITION) == Some(&true) {
        tests = test_arguments::files(&source.root_file, &source.manifest_dir)?;
        conditions::remove_unselected(&mut tests, &source.cfg);
    }
    let mut generated = String::new();
    render_files(
        &files,
        &tests,
        &libraries,
        ParseOptions {
            skip_private: true,
            inject_main: source.worker,
            application: true,
        },
        &RenderOptions {
            application: true,
            worker: source.worker,
            manifest_dir: source.manifest_dir.clone(),
            layer: source.layer.clone(),
            migrations: migrations(&source.manifest_dir)?,
            assets: assets(&source.manifest_dir.join("static"))?,
        },
        &mut generated,
    )?;
    Ok(generated)
}

/// Writes the component list of a library crate for `scafra::module!()`.
pub fn render_library_module(
    manifest_dir: impl AsRef<Path>,
    crate_name: &str,
    fits: Option<&str>,
    cfg: &CfgAnswers,
) -> io::Result<Result<String, Vec<String>>> {
    if let Some(Err(error)) = fits.map(compat::check_library) {
        return Ok(Err(vec![error]));
    }
    let manifest_dir = manifest_dir.as_ref();
    let mut files = Vec::new();
    collect_module_files(
        &manifest_dir.join("src/lib.rs"),
        manifest_dir,
        false,
        &mut files,
    )?;
    conditions::remove_unselected(&mut files, cfg);
    Ok(manifest::render_manifest(
        crate_name,
        fits.unwrap_or_default(),
        &files,
    ))
}

/// Tells Cargo to rebuild when a component file or migration is added or
/// removed. Call it from `build.rs`; `#[scafra::main]` finds changed files by
/// itself, but Cargo only notices new ones through a build script.
pub fn track_sources() {
    println!("cargo:rerun-if-changed=src");
    if Path::new("migrations").exists() {
        println!("cargo:rerun-if-changed=migrations");
    }
    if Path::new("static").exists() {
        println!("cargo:rerun-if-changed=static");
    }
    println!("cargo:rerun-if-changed=Cargo.toml");
}

/// Name and path of each file below `static`. Names that begin with a dot are
/// left out, and so are links, because they can point outside the project.
fn assets(root: &Path) -> io::Result<Vec<(String, String)>> {
    let mut found = Vec::new();
    let mut directories = vec![(root.to_path_buf(), String::new())];
    while let Some((directory, prefix)) = directories.pop() {
        if !directory.is_dir() {
            continue;
        }
        for entry in std::fs::read_dir(&directory)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let kind = entry.file_type()?;
            if kind.is_dir() {
                directories.push((entry.path(), format!("{prefix}{name}/")));
            } else if kind.is_file() {
                let path = entry.path().display().to_string();
                found.push((format!("{prefix}{name}"), path));
            }
        }
    }
    found.sort();
    Ok(found)
}

/// Finds `migrations/<version>_<description>.sql`.
fn migrations(manifest_dir: &Path) -> io::Result<Vec<(i64, String, String)>> {
    migration_files(&manifest_dir.join("migrations"))
}

/// Version, description and absolute path of each `.sql` file in a directory.
#[doc(hidden)]
pub fn migration_files(directory: &Path) -> io::Result<Vec<(i64, String, String)>> {
    if !directory.is_dir() {
        return Ok(Vec::new());
    }
    let mut result = Vec::<(i64, String, String)>::new();
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        if path.extension().and_then(|value| value.to_str()) != Some("sql") {
            continue;
        }
        let stem = path
            .file_stem()
            .and_then(|value| value.to_str())
            .unwrap_or_default();
        let (version, description) = stem
            .split_once('_')
            .and_then(|(version, description)| {
                Some((version.parse::<i64>().ok()?, description.replace('_', " ")))
            })
            .ok_or_else(|| {
                invalid_data(crate::with_code("SCF0307", format!(
                    "migration `{}` must be named `<version>_<description>.sql`, for example `0001_create_orders.sql`",
                    path.display()
                )))
            })?;
        if let Some((_, _, first)) = result.iter().find(|(other, _, _)| *other == version) {
            return Err(invalid_data(crate::with_code(
                "SCF0307",
                format!(
                    "migrations `{first}` and `{}` both have version {version}",
                    path.display()
                ),
            )));
        }
        result.push((version, description, path.display().to_string()));
    }
    result.sort();
    Ok(result)
}

fn invalid_data(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

fn render_files(
    files: &[model::SourceFile],
    tests: &[model::SourceFile],
    libraries: &[manifest::LibraryModule],
    parse: ParseOptions,
    render: &RenderOptions,
    generated: &mut String,
) -> io::Result<()> {
    match parse_graph_with(files, tests, libraries, parse)? {
        Ok(model) => render_graph_with(&model, render, generated),
        Err(errors) => {
            for error in errors {
                generated.push_str(&format!("compile_error!({error:?});\n"));
            }
        }
    }
    Ok(())
}

/// Discovers source modules, stages the generated module artifact, and runs
/// explicit build-time extensions before committing all artifacts.
pub fn discover_with_extensions(
    source_root: impl AsRef<Path>,
    extensions: Vec<Box<dyn BuildExtension>>,
) -> Result<(), BuildPipelineError> {
    let context = current_build_context(source_root).map_err(discovery_failure)?;
    let generated = render_modules(context.source_root()).map_err(discovery_failure)?;
    run_discovery_extensions(context, generated, extensions)
}

/// Discovers source modules and the typed graph, then runs explicit build-time
/// extensions before committing all artifacts.
pub fn discover_graph_with_extensions(
    source_root: impl AsRef<Path>,
    extensions: Vec<Box<dyn BuildExtension>>,
) -> Result<(), BuildPipelineError> {
    let context = current_build_context(source_root).map_err(discovery_failure)?;
    let generated = render_graph_source(context.source_root(), context.manifest_dir())
        .map_err(discovery_failure)?;
    run_discovery_extensions(context, generated, extensions)
}

fn current_build_context(source_root: impl AsRef<Path>) -> io::Result<BuildContext> {
    let manifest_dir =
        PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "CARGO_MANIFEST_DIR is not set")
        })?);
    let out_dir = PathBuf::from(
        env::var_os("OUT_DIR")
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "OUT_DIR is not set"))?,
    );
    let source_root = manifest_dir.join(source_root.as_ref());
    println!("cargo:rerun-if-changed={}", source_root.display());
    Ok(BuildContext::new(manifest_dir, source_root, out_dir))
}

fn render_modules(source_root: &Path) -> io::Result<String> {
    let mut root = ModuleNode::default();
    collect_files(source_root, &mut Vec::new(), &mut root)?;

    let mut generated = String::from("// @generated by scafra-build; do not edit.\n");
    render_node(&root, 0, &mut generated);
    Ok(generated)
}

fn render_graph_source(source_root: &Path, manifest_dir: &Path) -> io::Result<String> {
    let mut root = ModuleNode::default();
    collect_files(source_root, &mut Vec::new(), &mut root)?;
    let mut files = Vec::new();
    collect_source_files(
        source_root,
        &mut Vec::new(),
        manifest_dir,
        false,
        &mut files,
    )?;

    let mut generated = String::from("// @generated by scafra-build; do not edit.\n");
    render_node(&root, 0, &mut generated);
    render_files(
        &files,
        &[],
        &[],
        ParseOptions::default(),
        &RenderOptions::default(),
        &mut generated,
    )?;
    Ok(generated)
}

fn run_discovery_extensions(
    context: BuildContext,
    generated: String,
    extensions: Vec<Box<dyn BuildExtension>>,
) -> Result<(), BuildPipelineError> {
    let mut output = BuildOutput::new();
    output
        .emit(GENERATED_MODULES_PATH, generated)
        .map_err(|error| BuildPipelineError::OutputFailure {
            metadata: None,
            error,
        })?;
    run_extensions(extensions, &context, &mut output)?;
    output
        .commit(context.output_dir())
        .map_err(|(path, source)| BuildPipelineError::CommitFailure { path, source })
}

fn discovery_failure(source: io::Error) -> BuildPipelineError {
    BuildPipelineError::DiscoveryFailure { source }
}

#[cfg(test)]
mod tests;
