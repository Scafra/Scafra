//! `scafra kubernetes`: what a cluster needs to run the application.

use std::{fs, path::PathBuf};

use anyhow::{bail, Context, Result};
use scafra_config::ConfigLoader;

use crate::project::Project;

/// Between the end of the application and the signal that cannot be refused.
const MARGIN: u64 = 5;

pub(crate) struct Options {
    pub(crate) image: Option<String>,
    pub(crate) output: PathBuf,
    pub(crate) replicas: u32,
    pub(crate) namespace: Option<String>,
    pub(crate) force: bool,
}

/// What the configuration for production says.
#[derive(Debug, Clone, PartialEq)]
struct Facts {
    name: String,
    image: String,
    namespace: Option<String>,
    replicas: u32,
    /// `None` for a program without a web server.
    web: Option<Web>,
    grace: u64,
    has_database: bool,
    /// The application runs the migrations itself.
    migrates: bool,
    /// Data in a file, which only one instance can have.
    has_files: bool,
}

#[derive(Debug, Clone, PartialEq)]
struct Web {
    port: u16,
    /// The port and the endpoints for the cluster, when they are on.
    probes: Option<(u16, [bool; 2])>,
}

pub(crate) fn kubernetes(project: &Project, options: &Options) -> Result<()> {
    let facts = Facts::read(project, options)?;
    if options.output.exists() && !options.force {
        bail!(
            "{} exists already; `--force` replaces it",
            options.output.display()
        );
    }
    fs::write(&options.output, facts.write())
        .with_context(|| format!("could not write {}", options.output.display()))?;
    println!("Wrote {}", options.output.display());
    if facts.web.as_ref().is_some_and(|web| web.probes.is_none()) {
        println!(
            "The cluster only sees whether the port is open. Run `scafra add actuator`, and \
             write again: then it asks whether the application is ready."
        );
    }
    println!(
        "Secrets are not in the file. Make them as environment variables:\n  \
         kubectl create secret generic {}-secrets --from-env-file=production.env",
        facts.name
    );
    println!("Start it: kubectl apply -f {}", options.output.display());
    Ok(())
}

impl Facts {
    fn read(project: &Project, options: &Options) -> Result<Self> {
        let loader = ConfigLoader::new()
            .root(project.root())
            .profile("production");
        let find = |key: &str| loader.lookup(key).ok().flatten();
        let number = |key: &str| find(key).and_then(|value| value.parse::<u64>().ok());
        let is_on = |key: &str| find(key).is_some_and(|value| value == "true");
        let port = |key: &str| number(key).and_then(|port| u16::try_from(port).ok());

        let (name, version) = project.name_and_version()?;
        let server = port("server.port").unwrap_or(8080);
        let probes = is_on("actuator.enabled").then(|| {
            // Without a list, `live` and `ready` are on.
            let endpoints = find("actuator.endpoints");
            let has = |name: &str| {
                endpoints.as_ref().is_none_or(|all| {
                    all.split(|c: char| !c.is_alphanumeric())
                        .any(|one| one == name)
                })
            };
            let port = port("actuator.port").unwrap_or(server);
            (port, [has("live"), has("ready")])
        });
        let has_files = project.has_feature("sqlite");
        Ok(Self {
            image: options
                .image
                .clone()
                .unwrap_or_else(|| format!("{name}:{version}")),
            name: name.replace('_', "-"),
            namespace: options.namespace.clone(),
            replicas: if has_files { 1 } else { options.replicas },
            web: project.has_web().then_some(Web {
                port: server,
                probes,
            }),
            grace: number("shutdown.grace_period_seconds").unwrap_or(30) + MARGIN,
            has_database: project.has_database(),
            migrates: is_on("data.migrate"),
            has_files,
        })
    }

    fn write(&self) -> String {
        let mut documents = vec![self.deployment()];
        if self.web.is_some() {
            documents.push(self.service());
        }
        if self.has_files {
            documents.push(self.volume());
        }
        if self.replicas > 1 {
            documents.push(self.budget());
        }
        format!(
            "# Written by `scafra kubernetes` from the configuration for production.\n\
             # Change it as you like, or write it again when the configuration changes.\n{}",
            documents.join("---\n")
        )
    }

    fn metadata(&self) -> String {
        let mut text = format!("metadata:\n  name: {}\n", self.name);
        if let Some(namespace) = &self.namespace {
            text.push_str(&format!("  namespace: {namespace}\n"));
        }
        text.push_str(&format!(
            "  labels:\n    app.kubernetes.io/name: {}\n",
            self.name
        ));
        text
    }

    /// The parts that the program and its migrations have in common.
    fn container(&self) -> String {
        let mut text = format!(
            "          image: {image}
          env:
            - name: SCAFRA_PROFILE
              value: production
          envFrom:
            - secretRef:
                name: {name}-secrets
                optional: true
          securityContext:
            allowPrivilegeEscalation: false
            readOnlyRootFilesystem: true
            capabilities:
              drop: [ALL]
          volumeMounts:
            - name: tmp
              mountPath: /tmp
",
            image = self.image,
            name = self.name,
        );
        if self.has_files {
            text.push_str("            - name: data\n              mountPath: /data\n");
        }
        text
    }

    fn deployment(&self) -> String {
        let Self { name, grace, .. } = self;
        let strategy = if self.has_files {
            // Two instances cannot have the file at the same time.
            "    type: Recreate\n"
        } else {
            "    type: RollingUpdate\n    rollingUpdate:\n      maxUnavailable: 0\n      maxSurge: 1\n"
        };
        let mut text = format!(
            "apiVersion: apps/v1
kind: Deployment
{metadata}spec:
  replicas: {replicas}
  selector:
    matchLabels:
      app.kubernetes.io/name: {name}
  strategy:
{strategy}  template:
    metadata:
      labels:
        app.kubernetes.io/name: {name}
    spec:
      automountServiceAccountToken: false
      # `shutdown.grace_period_seconds`, and a margin.
      terminationGracePeriodSeconds: {grace}
      securityContext:
        runAsNonRoot: true
        runAsUser: 65532
        runAsGroup: 65532
        fsGroup: 65532
        seccompProfile:
          type: RuntimeDefault
",
            metadata = self.metadata(),
            replicas = self.replicas,
        );
        if self.has_database && !self.migrates {
            text.push_str(
                "      # Several pods can do it at once: the first one does, and the others wait.\n",
            );
            text.push_str(&format!(
                "      initContainers:\n        - name: migrate\n          args: [migrate]\n{}",
                self.container()
            ));
        }
        text.push_str(&format!(
            "      containers:\n        - name: {name}\n{}",
            self.container()
        ));
        text.push_str(
            "          # A place to begin. Look at what the application uses, and change it.
          resources:
            requests:
              cpu: 100m
              memory: 64Mi
            limits:
              memory: 256Mi
",
        );
        if let Some(web) = &self.web {
            text.push_str(&web.ports_and_probes());
        }
        text.push_str("      volumes:\n        - name: tmp\n          emptyDir: {}\n");
        if self.has_files {
            text.push_str(&format!(
                "        - name: data\n          persistentVolumeClaim:\n            claimName: {name}\n"
            ));
        }
        text
    }

    fn service(&self) -> String {
        format!(
            "apiVersion: v1
kind: Service
{}spec:
  selector:
    app.kubernetes.io/name: {}
  ports:
    - name: http
      port: 80
      targetPort: http
",
            self.metadata(),
            self.name,
        )
    }

    fn volume(&self) -> String {
        format!(
            "apiVersion: v1
kind: PersistentVolumeClaim
{}spec:
  accessModes: [ReadWriteOnce]
  resources:
    requests:
      storage: 1Gi
",
            self.metadata()
        )
    }

    /// The cluster leaves one instance when it moves the others.
    fn budget(&self) -> String {
        format!(
            "apiVersion: policy/v1
kind: PodDisruptionBudget
{}spec:
  minAvailable: 1
  selector:
    matchLabels:
      app.kubernetes.io/name: {}
",
            self.metadata(),
            self.name,
        )
    }
}

impl Web {
    fn ports_and_probes(&self) -> String {
        let mut text = format!(
            "          ports:\n            - name: http\n              containerPort: {}\n",
            self.port
        );
        let port = match self.probes {
            Some((port, _)) if port != self.port => {
                text.push_str(&format!(
                    "            - name: actuator\n              containerPort: {port}\n"
                ));
                "actuator"
            }
            _ => "http",
        };
        let [live, ready] = self.probes.map_or([false, false], |(_, probes)| probes);
        let ask = |path: Option<&str>| match path {
            Some(path) => {
                format!("            httpGet:\n              path: {path}\n              port: {port}\n")
            }
            None => "            tcpSocket:\n              port: http\n".to_owned(),
        };
        // Five minutes to start. The others begin after that.
        text.push_str(&format!(
            "          startupProbe:\n{}            periodSeconds: 2\n            failureThreshold: 150\n",
            ask(live.then_some("/health/started"))
        ));
        if live {
            text.push_str(&format!(
                "          livenessProbe:\n{}            periodSeconds: 10\n            timeoutSeconds: 5\n",
                ask(Some("/live"))
            ));
        }
        text.push_str(&format!(
            "          readinessProbe:\n{}            periodSeconds: 5\n            timeoutSeconds: 3\n            failureThreshold: 2\n",
            ask(ready.then_some("/ready"))
        ));
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> Facts {
        Facts {
            name: "shop".to_owned(),
            image: "registry.example.com/shop:1.2.0".to_owned(),
            namespace: None,
            replicas: 2,
            web: Some(Web {
                port: 3000,
                probes: Some((3000, [true, true])),
            }),
            grace: 45,
            has_database: true,
            migrates: false,
            has_files: false,
        }
    }

    #[test]
    fn the_file_follows_the_configuration() {
        let text = facts().write();
        for expected in [
            "containerPort: 3000",
            "path: /ready\n              port: http",
            "terminationGracePeriodSeconds: 45",
            "args: [migrate]",
            "minAvailable: 1",
            "maxUnavailable: 0",
        ] {
            assert!(text.contains(expected), "{expected}\n{text}");
        }

        let mut own_port = facts();
        own_port.migrates = true;
        own_port.web = Some(Web {
            port: 3000,
            probes: Some((9000, [true, false])),
        });
        let text = own_port.write();
        assert!(text.contains("path: /live\n              port: actuator"));
        assert!(text.contains("readinessProbe:\n            tcpSocket:"));
        assert!(!text.contains("initContainers"));

        let worker = Facts {
            web: None,
            has_files: true,
            replicas: 1,
            ..facts()
        };
        let text = worker.write();
        assert!(text.contains("kind: PersistentVolumeClaim") && text.contains("type: Recreate"));
        assert!(!text.contains("Probe") && !text.contains("kind: Service"));
        // For `kubeconform`, see scripts/check-kubernetes.sh.
        if let Some(directory) = std::env::var_os("SCAFRA_KUBERNETES_OUTPUT") {
            let directory = PathBuf::from(directory);
            for (index, text) in [facts(), own_port, worker]
                .iter()
                .map(Facts::write)
                .enumerate()
            {
                fs::write(directory.join(format!("{index}.yaml")), text).unwrap();
            }
        }
    }
}
