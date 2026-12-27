//! `scafra package`: a container image with the application and nothing else.
//!
//! The image has no shell and no package manager, and the program does not run
//! as root. The program is built inside a container as well, so it fits the
//! image whatever computer it is made on.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{bail, Context, Result};
use serde_json::Value;

use crate::project::Project;

/// `nonroot` has no shell. `cc` has what a Rust program needs.
const RUNTIME_IMAGE: &str = "gcr.io/distroless/cc-debian12:nonroot";
/// The user in that image. Kubernetes needs the number to know it is not root.
const USER: &str = "65532:65532";

pub(crate) struct Options {
    pub(crate) tag: Option<String>,
    pub(crate) bin: Option<String>,
    pub(crate) binary: Option<PathBuf>,
    pub(crate) rust_image: Option<String>,
    pub(crate) write: bool,
    pub(crate) arguments: Vec<String>,
}

/// What Cargo knows about the application.
struct Application {
    name: String,
    version: String,
    program: String,
    /// The folder that is sent to the container runtime. It has the project and
    /// every crate that is used by its path.
    context: PathBuf,
    /// The parts of the folder that are needed.
    sources: Vec<PathBuf>,
}

pub(crate) fn package(project: &Project, options: &Options) -> Result<()> {
    let root =
        crate::filesystem::canonical(project.root()).context("could not find the project")?;
    let application = Application::read(&root, options.bin.as_deref())?;
    let settings = settings(&root)?;
    let image = Image {
        application: &application,
        root: &root,
        settings: &settings,
        has_files: project.has_feature("sqlite"),
        rust_image: options.rust_image.clone().unwrap_or_else(rust_image),
        binary: options.binary.is_some(),
    };
    let directory = if options.write {
        root.clone()
    } else {
        root.join("target/scafra/package")
    };
    fs::create_dir_all(&directory)
        .with_context(|| format!("could not make {}", directory.display()))?;
    let file = directory.join("Dockerfile");
    if options.write && file.exists() {
        bail!("{} exists already", file.display());
    }
    let context = match &options.binary {
        Some(binary) => prepare_binary(&directory, binary, &root, &settings, &application)?,
        None => application.context.clone(),
    };
    write(&file, &image.dockerfile()?)?;
    let ignored = directory.join("Dockerfile.dockerignore");
    write(&ignored, &image.ignored()?)?;
    let tag = options
        .tag
        .clone()
        .unwrap_or_else(|| format!("{}:{}", application.name, application.version));
    if options.write {
        println!("Wrote {}", file.display());
        println!(
            "Build it: docker build -t {tag} -f {} {}",
            file.display(),
            context.display()
        );
        return Ok(());
    }

    let runtime = runtime()?;
    let mut command = Command::new(&runtime);
    command.args(["build", "--tag", &tag, "--file"]).arg(&file);
    if runtime == "podman" {
        command.arg("--ignorefile").arg(&ignored);
    }
    if let Some(commit) = commit(&root) {
        command.args(["--build-arg", &format!("SCAFRA_BUILD_COMMIT={commit}")]);
    }
    command.args(&options.arguments).arg(&context);
    // The Docker of older systems reads the ignored files only with BuildKit.
    let status = command
        .env("DOCKER_BUILDKIT", "1")
        .status()
        .with_context(|| format!("could not start {runtime}"))?;
    if !status.success() {
        bail!("the image could not be built; the reason is above");
    }
    let size = Command::new(&runtime)
        .args(["image", "inspect", "--format", "{{.Size}}", &tag])
        .output()
        .ok()
        .and_then(|output| {
            String::from_utf8(output.stdout)
                .ok()?
                .trim()
                .parse::<u64>()
                .ok()
        });
    match size {
        Some(size) => println!("\nBuilt {tag}, {} MB", size.div_ceil(1_000_000)),
        None => println!("\nBuilt {tag}"),
    }
    println!("It has no shell, and does not run as root. It starts with the profile `production`.");
    Ok(())
}

impl Application {
    fn read(root: &Path, bin: Option<&str>) -> Result<Self> {
        let output = Command::new("cargo")
            .args(["metadata", "--format-version", "1"])
            .current_dir(root)
            .stderr(std::process::Stdio::inherit())
            .output()
            .context("could not start cargo")?;
        if !output.status.success() {
            bail!("cargo could not read the project; the reason is above");
        }
        let metadata = serde_json::from_slice::<Value>(&output.stdout)?;
        Self::from(&metadata, root, bin)
    }

    fn from(metadata: &Value, root: &Path, bin: Option<&str>) -> Result<Self> {
        let packages = metadata["packages"]
            .as_array()
            .context("cargo named no packages")?;
        // Crates from a registry have a source. The others are on this computer.
        let local = packages
            .iter()
            .filter(|package| package["source"].is_null())
            .filter_map(|package| {
                let manifest = Path::new(package["manifest_path"].as_str()?);
                Some((manifest.parent()?.to_path_buf(), package))
            })
            .collect::<Vec<_>>();
        let (_, package) = local
            .iter()
            .find(|(directory, _)| directory == root)
            .context("run it in the folder of the application")?;
        let programs = package["targets"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|target| {
                target["kind"]
                    .as_array()
                    .is_some_and(|kinds| kinds.iter().any(|kind| kind == "bin"))
            })
            .filter_map(|target| target["name"].as_str())
            .collect::<Vec<_>>();
        let program = match (bin, programs.as_slice()) {
            (Some(bin), programs) if programs.contains(&bin) => bin,
            (Some(bin), _) => bail!("the project has no program `{bin}`"),
            (None, [program]) => program,
            (None, []) => bail!("the project has no program"),
            (None, programs) => bail!("choose a program with `--bin`: {}", programs.join(", ")),
        };
        let workspace = metadata["workspace_root"].as_str().map_or(root, Path::new);
        let mut directories = local
            .iter()
            .map(|(directory, _)| directory.clone())
            .collect::<Vec<_>>();
        directories.push(workspace.to_path_buf());
        let context =
            common_directory(&directories).context("the crates have no folder in common")?;
        let mut sources = directories
            .iter()
            .map(|directory| outermost_manifest(directory, &context))
            .collect::<Vec<_>>();
        sources.sort();
        sources.dedup();
        let text = |name: &str| package[name].as_str().unwrap_or_default().to_owned();
        Ok(Self {
            name: text("name"),
            version: text("version"),
            program: program.to_owned(),
            context,
            sources,
        })
    }
}

fn common_directory(directories: &[PathBuf]) -> Option<PathBuf> {
    let (first, others) = directories.split_first()?;
    first
        .ancestors()
        .find(|ancestor| others.iter().all(|other| other.starts_with(ancestor)))
        .filter(|common| common.parent().is_some())
        .map(Path::to_path_buf)
}

/// Cargo reads the manifest of the workspace that a crate is in, and those of
/// its members, so all of them have to be there.
fn outermost_manifest(directory: &Path, context: &Path) -> PathBuf {
    directory
        .ancestors()
        .take_while(|ancestor| ancestor.starts_with(context))
        .filter(|ancestor| ancestor.join("Cargo.toml").is_file())
        .last()
        .unwrap_or(directory)
        .to_path_buf()
}

/// The files that the program reads when it starts. Those for development and
/// for tests stay at home.
fn settings(root: &Path) -> Result<Vec<String>> {
    let mut found = Vec::new();
    for directory in ["", "src/resources/"] {
        let Ok(entries) = fs::read_dir(root.join(directory)) else {
            continue;
        };
        for entry in entries {
            let name = entry?.file_name().to_string_lossy().into_owned();
            if is_setting(&name) {
                found.push(format!("{directory}{name}"));
            }
        }
    }
    found.sort();
    Ok(found)
}

fn is_setting(name: &str) -> bool {
    let Some((stem, extension)) = name.rsplit_once('.') else {
        return false;
    };
    if !["yaml", "yml", "properties"].contains(&extension) {
        return false;
    }
    match stem.strip_prefix("application") {
        Some("") => true,
        Some(profile) => profile
            .strip_prefix('-')
            .is_some_and(|profile| !["dev", "development", "local", "test"].contains(&profile)),
        None => false,
    }
}

struct Image<'a> {
    application: &'a Application,
    root: &'a Path,
    settings: &'a [String],
    has_files: bool,
    rust_image: String,
    /// The program was built somewhere else.
    binary: bool,
}

impl Image<'_> {
    fn dockerfile(&self) -> Result<String> {
        let program = &self.application.program;
        let project = relative(self.root, &self.application.context)?;
        let mut lines = vec![
            "# Written by `scafra package`. Give it `--write` to keep a copy and change it."
                .to_owned(),
            format!("FROM {} AS build", self.rust_image),
        ];
        let from = if self.binary {
            lines.push("WORKDIR /source".to_owned());
            "."
        } else {
            lines.push("WORKDIR /source".to_owned());
            lines.push("COPY . .".to_owned());
            if !project.is_empty() {
                lines.push(format!("WORKDIR {}", quoted(&format!("/source/{project}"))));
            }
            lines.push("ARG SCAFRA_BUILD_COMMIT=\"\"".to_owned());
            lines.push(format!(
                "RUN --mount=type=cache,target=/usr/local/cargo/registry \\\n    --mount=type=cache,target=/target,id=scafra-{} \\\n    CARGO_TARGET_DIR=/target cargo build --release --locked --bin {program} \\\n    && cp /target/release/{program} /application",
                self.application.name
            ));
            project.as_str()
        };
        if self.has_files {
            lines.push("RUN mkdir /data".to_owned());
        }
        lines.push(String::new());
        lines.push(format!("FROM {RUNTIME_IMAGE}"));
        lines.push("WORKDIR /app".to_owned());
        let source = if self.binary {
            format!(
                "COPY {}",
                array(&["application", &format!("/app/{program}")])
            )
        } else {
            format!(
                "COPY --from=build {}",
                array(&["/application", &format!("/app/{program}")])
            )
        };
        lines.push(source);
        for setting in self.settings {
            let path = if from.is_empty() || from == "." {
                setting.clone()
            } else {
                format!("{from}/{setting}")
            };
            lines.push(format!(
                "COPY {}",
                array(&[&path, &format!("/app/{setting}")])
            ));
        }
        if self.has_files {
            lines.push(format!("COPY --from=build --chown={USER} /data /data"));
            lines.push("VOLUME /data".to_owned());
        }
        // The program must be reached from outside the container.
        lines.push("ENV SCAFRA_PROFILE=production SCAFRA_SERVER_HOST=0.0.0.0".to_owned());
        lines.push(format!("USER {USER}"));
        lines.push(format!("EXPOSE {}", port(self.root)));
        lines.push(format!(
            "ENTRYPOINT {}",
            array(&[&format!("/app/{program}")])
        ));
        Ok(lines.join("\n") + "\n")
    }

    /// Only the sources are sent. A secret in a file beside them is not.
    fn ignored(&self) -> Result<String> {
        if self.binary {
            return Ok(String::new());
        }
        let mut text = String::new();
        let context = &self.application.context;
        if !self
            .application
            .sources
            .iter()
            .any(|source| source == context)
        {
            text.push_str("*\n");
            for source in &self.application.sources {
                text.push_str(&format!("!{}\n", relative(source, context)?));
            }
        }
        for name in [
            "target",
            ".git",
            ".env*",
            "node_modules",
            "*.db",
            "*.db-*",
            "*.sqlite",
            "*.pem",
            "*.key",
        ] {
            text.push_str(&format!("**/{name}\n"));
        }
        Ok(text)
    }
}

/// Puts a program that exists already beside its settings.
fn prepare_binary(
    directory: &Path,
    binary: &Path,
    root: &Path,
    settings: &[String],
    application: &Application,
) -> Result<PathBuf> {
    let content =
        fs::read(binary).with_context(|| format!("could not read {}", binary.display()))?;
    if !content.starts_with(b"\x7fELF") {
        bail!("{} is not a program for Linux", binary.display());
    }
    let context = directory.join(&application.program);
    for setting in settings {
        let to = context.join(setting);
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(root.join(setting), &to).with_context(|| format!("could not copy {setting}"))?;
    }
    fs::create_dir_all(&context)?;
    let to = context.join("application");
    fs::copy(binary, &to).with_context(|| format!("could not write {}", to.display()))?;
    Ok(context)
}

fn write(path: &Path, text: &str) -> Result<()> {
    fs::write(path, text).with_context(|| format!("could not write {}", path.display()))
}

/// With `/` on every system, as Docker reads it.
fn relative(path: &Path, context: &Path) -> Result<String> {
    let path = path
        .strip_prefix(context)
        .context("a crate is outside the folder of the image")?;
    let parts = path.iter().map(|part| part.to_string_lossy());
    Ok(parts.collect::<Vec<_>>().join("/"))
}

fn quoted(text: &str) -> String {
    format!("{text:?}")
}

fn array(texts: &[&str]) -> String {
    Value::from(texts.to_vec()).to_string()
}

fn port(root: &Path) -> u16 {
    let port = scafra_config::ConfigLoader::new()
        .root(root)
        .lookup("server.port");
    port.ok()
        .flatten()
        .and_then(|port| port.parse().ok())
        .unwrap_or(8080)
}

/// The same version of Rust as on this computer, with the same Debian as in the
/// image.
fn rust_image() -> String {
    let version = Command::new("rustc")
        .arg("--version")
        .output()
        .ok()
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .and_then(|text| text.split_whitespace().nth(1).map(str::to_owned))
        .filter(|version| {
            version
                .chars()
                .all(|part| part.is_ascii_digit() || part == '.')
        });
    format!(
        "docker.io/library/rust:{}-slim-bookworm",
        version.as_deref().unwrap_or("1")
    )
}

fn commit(root: &Path) -> Option<String> {
    let output = Command::new("git")
        .args(["rev-parse", "--short=12", "HEAD"])
        .current_dir(root)
        .stderr(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|output| output.status.success())?;
    Some(String::from_utf8(output.stdout).ok()?.trim().to_owned())
}

fn runtime() -> Result<String> {
    if let Ok(chosen) = std::env::var("SCAFRA_CONTAINER_RUNTIME") {
        return Ok(chosen);
    }
    ["docker", "podman"]
        .into_iter()
        .find(|program| {
            Command::new(program)
                .arg("version")
                .output()
                .is_ok_and(|output| output.status.success())
        })
        .map(str::to_owned)
        .context("install Docker or Podman and start it, or write only the file with `--write`")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn application(directory: &Path) -> Application {
        for name in ["shop", "kit/part", "kit"] {
            fs::create_dir_all(directory.join(name)).unwrap();
            fs::write(directory.join(name).join("Cargo.toml"), "").unwrap();
        }
        let package = |name: &str, folder: &str, kind: &str, source: Value| {
            json!({
                "name": name, "version": "1.2.0", "source": source,
                "manifest_path": directory.join(folder).join("Cargo.toml"),
                "targets": [{ "name": name, "kind": [kind] }],
            })
        };
        let metadata = json!({
            "workspace_root": directory.join("shop"),
            "packages": [
                package("shop", "shop", "bin", Value::Null),
                package("part", "kit/part", "lib", Value::Null),
                package("serde", "elsewhere", "lib", json!("registry+https://example.com")),
            ],
        });
        Application::from(&metadata, &directory.join("shop"), None).unwrap()
    }

    #[test]
    fn the_image_has_the_program_and_its_settings_only() {
        let directory = std::env::temp_dir().join(format!("scafra-package-{}", std::process::id()));
        let application = application(&directory);
        let root = directory.join("shop");
        for name in [
            "application.yaml",
            "application-dev.yaml",
            "application-production.yaml",
        ] {
            fs::write(root.join(name), "server:\n  port: 9000\n").unwrap();
        }
        let settings = settings(&root).unwrap();
        assert_eq!(
            settings,
            ["application-production.yaml", "application.yaml"]
        );
        assert_eq!(application.context, directory);
        let image = Image {
            application: &application,
            root: &root,
            settings: &settings,
            has_files: false,
            rust_image: "rust:1-slim-bookworm".to_owned(),
            binary: false,
        };
        let text = image.dockerfile().unwrap();
        assert!(text.contains("WORKDIR \"/source/shop\""), "{text}");
        assert!(
            text.contains("COPY [\"shop/application.yaml\",\"/app/application.yaml\"]"),
            "{text}"
        );
        assert!(text.contains("USER 65532:65532\nEXPOSE 9000\n"), "{text}");
        assert!(text.ends_with("ENTRYPOINT [\"/app/shop\"]\n"), "{text}");
        let ignored = image.ignored().unwrap();
        // The whole workspace that the other crate is in, and nothing else.
        assert!(
            ignored.starts_with("*\n!kit\n!shop\n**/target\n"),
            "{ignored}"
        );
        fs::remove_dir_all(directory).unwrap();
    }
}
