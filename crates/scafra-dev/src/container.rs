use std::{
    ffi::OsString,
    io,
    net::{Ipv4Addr, SocketAddr, TcpStream},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

/// Marks the containers that Scafra started.
const LABEL: &str = "scafra.dev-service";

/// A service that runs in a container on this machine.
///
/// ```no_run
/// use scafra_dev::Container;
///
/// let endpoint = Container::new("postgres", "postgres:17-alpine", 5432)
///     .environment("POSTGRES_PASSWORD", "scafra")
///     .ready_when(["pg_isready", "-h", "127.0.0.1"])
///     .start("shop")?;
/// println!("listening on port {}", endpoint.port());
/// # Ok::<(), scafra_dev::DevError>(())
/// ```
#[derive(Debug, Clone)]
pub struct Container {
    name: String,
    image: String,
    ports: Vec<u16>,
    known_port: bool,
    environment: Vec<(String, String)>,
    arguments: Vec<String>,
    ready: Vec<String>,
    patience: Duration,
}

/// Where a running service answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    ports: Vec<u16>,
}

impl Endpoint {
    /// The port on this machine for the first port of the container.
    pub fn port(&self) -> u16 {
        self.ports.first().copied().unwrap_or_default()
    }

    /// The ports in the order they were declared.
    pub fn ports(&self) -> &[u16] {
        &self.ports
    }
}

/// A container that Scafra started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Service {
    /// The name of the container.
    pub container: String,
    /// What it is, such as `PostgreSQL`.
    pub service: String,
    /// In the words of the container runtime, for example `Up 2 hours`.
    pub status: String,
}

/// Why a server for development was not started.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum DevError {
    /// There is neither Docker nor Podman.
    #[error(
        "`{service}` is not configured, and neither Docker nor Podman can be used to start it: \
         {reason}\n  help: start Docker or Podman, or set the address of `{service}` in the configuration\
         \n  help: `scafra explain SCF0620` tells more"
    )]
    NoRuntime {
        /// What was needed.
        service: String,
        /// What the program said.
        reason: String,
    },
    /// The container did not start.
    #[error(
        "the container for `{service}` could not be started: {reason}\
         \n  help: `scafra explain SCF0621` tells more"
    )]
    Failed {
        /// What was needed.
        service: String,
        /// What the program said.
        reason: String,
    },
    /// The server in the container does not answer.
    #[error(
        "the container for `{service}` did not get ready in {seconds} seconds; \
         `{runtime} logs {container}` shows why"
    )]
    NotReady {
        /// What was needed.
        service: String,
        /// The name of the container.
        container: String,
        /// `docker` or `podman`.
        runtime: String,
        /// How long it had.
        seconds: u64,
    },
}

/// `postgres:17` as `docker.io/library/postgres:17`. Docker knows where a short
/// name is, and Podman asks for a list that most computers do not have.
fn full_name(image: &str) -> String {
    match image.split_once('/') {
        None => format!("docker.io/library/{image}"),
        Some((server, _)) if server.contains(['.', ':']) || server == "localhost" => {
            image.to_owned()
        }
        Some(_) => format!("docker.io/{image}"),
    }
}

/// A port that nobody uses now.
fn free_port() -> std::io::Result<u16> {
    let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    Ok(listener.local_addr()?.port())
}

impl Container {
    /// A container with this name, image and port.
    pub fn new(name: impl Into<String>, image: impl Into<String>, port: u16) -> Self {
        Self {
            name: name.into(),
            image: image.into(),
            ports: vec![port],
            known_port: false,
            environment: Vec::new(),
            arguments: Vec::new(),
            ready: Vec::new(),
            patience: Duration::from_secs(120),
        }
    }

    /// The name of the container.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Chooses the port on this machine when the container is made, and writes it
    /// in the place of `{port}` in the environment and the arguments. Some
    /// services, such as Kafka, tell clients where they are.
    pub fn known_port(mut self) -> Self {
        self.known_port = true;
        self
    }

    /// Publishes one more port of the container.
    pub fn port(mut self, port: u16) -> Self {
        self.ports.push(port);
        self
    }

    /// Sets an environment variable in the container.
    pub fn environment(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.environment.push((name.into(), value.into()));
        self
    }

    /// Arguments for the program in the container.
    pub fn arguments<I: Into<String>>(mut self, arguments: impl IntoIterator<Item = I>) -> Self {
        self.arguments.extend(arguments.into_iter().map(Into::into));
        self
    }

    /// A command in the container that succeeds when the service answers.
    /// Without it, the service is ready when its port is open.
    pub fn ready_when<I: Into<String>>(mut self, command: impl IntoIterator<Item = I>) -> Self {
        self.ready = command.into_iter().map(Into::into).collect();
        self
    }

    /// Finds the container for `project`, or starts it, and waits until it
    /// answers. It keeps running, so the next start is quick. The ports are
    /// open to this machine only.
    ///
    /// `SCAFRA_DEV_<NAME>_IMAGE` replaces the image.
    pub fn start(&self, project: &str) -> Result<Endpoint, DevError> {
        let runtime = Runtime::find().map_err(|reason| DevError::NoRuntime {
            service: self.name.clone(),
            reason,
        })?;
        let container = format!("scafra-{}-{}", plain(project), plain(&self.name));
        let failed = |reason: String| DevError::Failed {
            service: self.name.clone(),
            reason,
        };
        self.ensure_running(&runtime, &container).map_err(failed)?;
        let ports = self
            .ports
            .iter()
            .map(|port| runtime.published_port(&container, *port))
            .collect::<Result<Vec<_>, _>>()
            .map_err(failed)?;
        let endpoint = Endpoint { ports };
        let deadline = Instant::now() + self.patience;
        while !self.is_ready(&runtime, &container, endpoint.port()) {
            if Instant::now() > deadline {
                return Err(DevError::NotReady {
                    service: self.name.clone(),
                    container,
                    runtime: runtime.program,
                    seconds: self.patience.as_secs(),
                });
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        Ok(endpoint)
    }

    fn image(&self) -> String {
        let name = plain(&self.name).to_ascii_uppercase().replace('-', "_");
        std::env::var(format!("SCAFRA_DEV_{name}_IMAGE"))
            .map_or_else(|_| full_name(&self.image), |image| full_name(&image))
    }

    /// Several tests can do this at the same time, so a container that somebody
    /// else made in the meantime is used.
    fn ensure_running(&self, runtime: &Runtime, container: &str) -> Result<(), String> {
        let deadline = Instant::now() + self.patience;
        while Instant::now() < deadline {
            let state = runtime.run(["inspect", "-f", "{{.State.Status}}", container]);
            match state.as_deref().map(str::trim) {
                Ok("running") => return Ok(()),
                Ok("exited" | "stopped") => runtime.run(["start", container]).map(drop)?,
                // Somebody else is starting it now.
                Ok(_) => std::thread::sleep(Duration::from_millis(200)),
                Err(_) => match self.create(runtime, container) {
                    Ok(()) => return Ok(()),
                    Err(error) if error.contains("already in use") => {
                        std::thread::sleep(Duration::from_millis(200));
                    }
                    Err(error) => return Err(error),
                },
            }
        }
        Err(format!("`{container}` does not start"))
    }

    fn create(&self, runtime: &Runtime, container: &str) -> Result<(), String> {
        let mut arguments = vec![
            "run".to_owned(),
            "--detach".to_owned(),
            "--name".to_owned(),
            container.to_owned(),
            "--label".to_owned(),
            format!("{LABEL}={}", self.name),
        ];
        let known = if self.known_port {
            free_port().map_err(|error| error.to_string())?.to_string()
        } else {
            String::new()
        };
        for (index, port) in self.ports.iter().enumerate() {
            let outside = if index == 0 { known.as_str() } else { "" };
            arguments.extend([
                "--publish".to_owned(),
                format!("127.0.0.1:{outside}:{port}"),
            ]);
        }
        let filled = |text: &str| {
            if self.known_port {
                text.replace("{port}", &known)
            } else {
                text.to_owned()
            }
        };
        for (name, value) in &self.environment {
            arguments.extend(["--env".to_owned(), format!("{name}={}", filled(value))]);
        }
        arguments.push(self.image());
        arguments.extend(self.arguments.iter().map(|argument| filled(argument)));
        runtime.run(arguments).map(drop)
    }

    fn is_ready(&self, runtime: &Runtime, container: &str, port: u16) -> bool {
        if self.ready.is_empty() {
            let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
            return TcpStream::connect_timeout(&address, Duration::from_secs(1)).is_ok();
        }
        let command = ["exec", container]
            .into_iter()
            .chain(self.ready.iter().map(String::as_str));
        runtime.run(command).is_ok()
    }
}

/// Every container that Scafra started on this machine.
pub fn services() -> Result<Vec<Service>, String> {
    let runtime = Runtime::find()?;
    let list = |label: &str| {
        runtime.run([
            "ps",
            "--all",
            "--filter",
            &format!("label={LABEL}"),
            "--format",
            &format!("{{{{.Names}}}}\t{{{{{label}}}}}\t{{{{.Status}}}}"),
        ])
    };
    // Docker has the first, and Podman the second. The program can be named
    // `docker` and be Podman.
    let list = list(&format!(".Label \"{LABEL}\""))
        .or_else(|_| list(&format!("index .Labels \"{LABEL}\"")))?;
    Ok(list
        .lines()
        .filter_map(|line| {
            let mut parts = line.split('\t').map(str::to_owned);
            Some(Service {
                container: parts.next()?,
                service: parts.next()?,
                status: parts.next()?,
            })
        })
        .collect())
}

/// Removes a container that Scafra started, with its data.
pub fn stop(service: &Service) -> Result<(), String> {
    Runtime::find()?
        .run(["rm", "--force", "--volumes", &service.container])
        .map(drop)
}

struct Runtime {
    program: String,
}

impl Runtime {
    /// `SCAFRA_CONTAINER_RUNTIME`, Docker or Podman: the first that works.
    fn find() -> Result<Self, String> {
        let chosen = std::env::var("SCAFRA_CONTAINER_RUNTIME").ok();
        let programs = match &chosen {
            Some(program) => vec![program.as_str()],
            None => vec!["docker", "podman"],
        };
        let mut reasons = Vec::new();
        for program in programs {
            let runtime = Self {
                program: program.to_owned(),
            };
            // `version` asks the server too, so it fails when Docker is
            // installed and not running.
            match runtime.run(["version"]) {
                Ok(_) => return Ok(runtime),
                Err(reason) => reasons.push(format!("`{program}`: {reason}")),
            }
        }
        Err(reasons.join("; "))
    }

    fn run<I: Into<OsString>>(
        &self,
        arguments: impl IntoIterator<Item = I>,
    ) -> Result<String, String> {
        let output = Command::new(&self.program)
            .args(arguments.into_iter().map(Into::into))
            .stdin(Stdio::null())
            .output()
            .map_err(|error| {
                if error.kind() == io::ErrorKind::NotFound {
                    "is not installed".to_owned()
                } else {
                    error.to_string()
                }
            })?;
        if output.status.success() {
            return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
        }
        let message = String::from_utf8_lossy(&output.stderr);
        // The last lines say what went wrong; the first ones show progress.
        let lines = message
            .lines()
            .filter(|line| !line.trim().is_empty())
            .collect::<Vec<_>>();
        Err(lines[lines.len().saturating_sub(3)..].join(" "))
    }

    fn published_port(&self, container: &str, port: u16) -> Result<u16, String> {
        let answer = self.run(["port", container, &format!("{port}/tcp")])?;
        answer
            .lines()
            .filter_map(|line| line.trim().rsplit_once(':'))
            .find_map(|(_, port)| port.parse().ok())
            .ok_or_else(|| format!("port {port} of `{container}` is not published"))
    }
}

/// A name that containers may have.
fn plain(name: &str) -> String {
    name.chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::full_name;

    #[test]
    fn an_image_has_a_name_that_podman_finds() {
        for (short, full) in [
            ("postgres:17-alpine", "docker.io/library/postgres:17-alpine"),
            ("apache/kafka:4", "docker.io/apache/kafka:4"),
            (
                "quay.io/keycloak/keycloak:26",
                "quay.io/keycloak/keycloak:26",
            ),
            ("localhost:5000/mine", "localhost:5000/mine"),
            ("localhost/mine", "localhost/mine"),
        ] {
            assert_eq!(full_name(short), full);
        }
    }
}
