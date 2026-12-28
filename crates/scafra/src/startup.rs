use crate::*;
use crate::{
    __private::GraphContext,
    launch::{run_hooks, run_shutdown_hooks, Deadline},
};
use scafra_core::LifecycleHooks;
use std::{
    future::Future,
    io::IsTerminal,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

fn server_shutdown_reason(error: &ServerError) -> ShutdownReason {
    match error {
        ServerError::GracefulShutdownTimeout { reason, .. } => *reason,
        ServerError::Web(
            WebError::DuplicateRoute { .. } | WebError::Bind { .. } | WebError::Tls(_),
        ) => ShutdownReason::StartupFailure,
        ServerError::Web(WebError::Server(source))
            if source.kind() == std::io::ErrorKind::InvalidInput =>
        {
            ShutdownReason::StartupFailure
        }
        _ => ShutdownReason::RuntimeFailure,
    }
}

/// Starts the standard Scafra server using the default local address.
pub async fn run() -> std::result::Result<(), StartupError> {
    run_with_loader(ConfigLoader::new()).await
}

/// Starts the standard application using a caller-supplied configuration loader.
/// File/profile/environment sources retain their normal precedence, followed by
/// the loader's explicit overrides. Validation and facade capability checks run
/// before logging, resource construction or listener startup.
pub async fn run_with_loader(loader: ConfigLoader) -> std::result::Result<(), StartupError> {
    run_inner(loader, |_| async { Ok((None, ())) }).await
}

/// Starts Scafra with a router composed from the application's typed graph.
/// The builder runs after validated configuration loads and before lifecycle
/// startup, so providers can use configured values without global state.
/// The server finalizes linked controller policies before binding, even when
/// the supplied router was assembled using low-level registration adapters.
/// Generated route-local guards preserve roles/scopes after nesting. This legacy
/// boundary also applies global security; use `run_with_finalized_router` and
/// `web::finish_managed_router` for nested explicit public overrides without
/// reinstalling middleware.
pub async fn run_with_router<F>(build_router: F) -> std::result::Result<(), StartupError>
where
    F: FnOnce(&ScafraConfig) -> std::result::Result<axum::Router, StartupError>,
{
    run_inner(ConfigLoader::new(), |config| {
        let result =
            build_router(&config).map(|router| (Some(web::ApplicationRouter::Raw(router)), ()));
        async move { result }
    })
    .await
}

/// Starts Scafra after asynchronously composing a router and its typed resource
/// set. The set remains owned by the application until HTTP requests, the
/// scheduler, and lifecycle hooks have shut down.
pub async fn run_with_resources<F, Fut, R>(
    build_application: F,
) -> std::result::Result<(), StartupError>
where
    F: FnOnce(ScafraConfig) -> Fut,
    Fut: Future<Output = std::result::Result<(axum::Router, R), StartupError>>,
    R: AsyncResourceSet,
{
    run_inner(ConfigLoader::new(), |config| async move {
        build_application(config)
            .await
            .map(|(router, resources)| (Some(web::ApplicationRouter::Raw(router)), resources))
    })
    .await
}

/// Runs an explicitly finalized composition without reinstalling middleware.
/// Use `web::finish_managed_router` to support nested controller public overrides.
pub async fn run_with_finalized_router<F>(build_router: F) -> std::result::Result<(), StartupError>
where
    F: FnOnce(&ScafraConfig) -> std::result::Result<web::FinalizedRouter, StartupError>,
{
    run_inner(ConfigLoader::new(), |config| {
        let result = build_router(&config)
            .map(|router| (Some(web::ApplicationRouter::Finalized(router)), ()));
        async move { result }
    })
    .await
}

/// Runs finalized typed graph composition while retaining managed resource owners.
pub async fn run_with_finalized_resources<F, Fut, R>(
    build_application: F,
) -> std::result::Result<(), StartupError>
where
    F: FnOnce(ScafraConfig) -> Fut,
    Fut: Future<Output = std::result::Result<(web::FinalizedRouter, R), StartupError>>,
    R: AsyncResourceSet,
{
    run_with_loader_and_resources(ConfigLoader::new(), build_application).await
}

/// Starts finalized typed composition with one authoritative configuration loader.
/// The final validated configuration reaches both the builder and every standard
/// runtime owner. A caller cannot enable unavailable facade capabilities through
/// an independently feature-unified configuration crate.
pub async fn run_with_loader_and_resources<F, Fut, R>(
    loader: ConfigLoader,
    build_application: F,
) -> std::result::Result<(), StartupError>
where
    F: FnOnce(ScafraConfig) -> Fut,
    Fut: Future<Output = std::result::Result<(web::FinalizedRouter, R), StartupError>>,
    R: AsyncResourceSet,
{
    run_inner(loader, |config| async move {
        build_application(config)
            .await
            .map(|(router, resources)| (Some(web::ApplicationRouter::Finalized(router)), resources))
    })
    .await
}

/// An application that is put together and not started.
pub(crate) struct Assembly<R> {
    pub(crate) router: Option<web::ApplicationRouter>,
    pub(crate) hooks: LifecycleHooks,
    pub(crate) resources: R,
}

async fn run_inner<F, Fut, R>(
    loader: ConfigLoader,
    build_runtime: F,
) -> std::result::Result<(), StartupError>
where
    F: FnOnce(ScafraConfig) -> Fut,
    Fut: Future<Output = std::result::Result<(Option<web::ApplicationRouter>, R), StartupError>>,
    R: AsyncResourceSet,
{
    run_application(&GraphContext::new(loader), false, |config| async move {
        let (router, resources) = build_runtime(config).await?;
        Ok(Assembly {
            router,
            hooks: LifecycleHooks::default(),
            resources,
        })
    })
    .await
}

/// Undoes a startup that failed after resources were created.
async fn roll_back<R: AsyncResourceSet>(
    application: Option<&mut Application>,
    resources: &R,
    policy: ShutdownPolicy,
) {
    let reason = ShutdownReason::StartupFailure;
    resources.request_shutdown(reason);
    if let Some(application) = application {
        if let Err(cleanup) = application.shutdown_with(reason, policy) {
            __private::log_cleanup_failure(&StartupError::from(cleanup));
        }
    }
    if let Err(cleanup) = resources.shutdown(reason, policy).await {
        __private::log_cleanup_failure(&StartupError::from(cleanup));
    }
}

/// Runs an application until it is asked to stop. `owns_process` lets the
/// shutdown deadline end the process.
pub(crate) async fn run_application<F, Fut, R>(
    context: &GraphContext,
    owns_process: bool,
    build_runtime: F,
) -> std::result::Result<(), StartupError>
where
    F: FnOnce(ScafraConfig) -> Fut,
    Fut: Future<Output = std::result::Result<Assembly<R>, StartupError>>,
    R: AsyncResourceSet,
{
    let work = serve_application(context, owns_process, build_runtime);
    crate::launch::with_log(context, work).await
}

async fn serve_application<F, Fut, R>(
    context: &GraphContext,
    owns_process: bool,
    build_runtime: F,
) -> std::result::Result<(), StartupError>
where
    F: FnOnce(ScafraConfig) -> Fut,
    Fut: Future<Output = std::result::Result<Assembly<R>, StartupError>>,
    R: AsyncResourceSet,
{
    let loader = context.loader();
    let config = context.config()?.clone();
    let profile = context.profile()?.to_owned();
    startup!(profile = %profile, root = %loader.configuration_root().display(), "configuration loaded");
    startup!(level = %config.logging.level, "logging initialized");
    #[cfg(feature = "bootui")]
    {
        let bootui_installed = inventory::iter::<scafra_config::ConfiguredExtensionRegistration>()
            .any(|extension| extension.name == "scafra-bootui");
        if config.bootui.enabled && !bootui_installed {
            scafra_foundation::warn!(
            "BootUI is enabled in configuration, but the scafra-bootui dependency is not installed"
        );
        } else {
            startup!(
                installed = bootui_installed,
                enabled = config.bootui.enabled,
                bind = %format!("{}:{}", config.bootui.host, config.bootui.port),
                path = %config.bootui.path,
                "BootUI status"
            );
        }
    }
    if config.startup.banner {
        print_startup_banner(&config, loader, &profile);
    }
    let ip = config
        .server
        .host
        .parse::<std::net::IpAddr>()
        .map_err(|error| StartupError::Address(error.to_string()))?;
    let address = std::net::SocketAddr::new(ip, config.server.port);
    #[allow(clippy::let_unit_value, unused_variables)]
    let tls = open_tls(&config)?;
    let Assembly {
        router,
        hooks,
        resources,
    } = build_runtime(config.clone()).await?;
    #[cfg(all(debug_assertions, feature = "devui"))]
    let router = router.map(|router| match router {
        web::ApplicationRouter::Finalized(router) if crate::devui::is_enabled(context) => {
            startup!(address = %format_args!("http://localhost:{}/_scafra", config.server.port), "Dev UI");
            web::ApplicationRouter::Finalized(crate::devui::install(context, router))
        }
        router => router,
    });
    #[cfg(debug_assertions)]
    let router = router.map(show_build_errors);
    let policy = config.shutdown.policy();
    let components = ApplicationContext::discover();
    startup!(
        components = components.metadata().len(),
        "application components discovered"
    );
    let mut application = Application::new(components);
    if let Err(error) = application.start() {
        roll_back(None, &resources, policy).await;
        return Err(StartupError::from(error));
    }
    startup!("application lifecycle started");
    if let Err(error) = run_hooks(hooks.start).await {
        roll_back(Some(&mut application), &resources, policy).await;
        return Err(error);
    }
    #[cfg(feature = "scheduler")]
    let scheduler = match Scheduler::try_start(&config.scheduler) {
        Ok(scheduler) => scheduler,
        Err(error) => {
            roll_back(Some(&mut application), &resources, policy).await;
            return Err(StartupError::from(error));
        }
    };
    #[cfg(feature = "scheduler")]
    startup!(enabled = config.scheduler.enabled, "scheduler initialized");
    let resources = Arc::new(resources);
    #[cfg(feature = "scheduler")]
    let scheduler_shutdown = scheduler.shutdown_handle();
    let resources_shutdown = Arc::clone(&resources);
    #[cfg(feature = "bootui")]
    let bootui_server = Arc::new(std::sync::Mutex::new(None::<scafra_bootui::BootUiServer>));
    #[cfg(feature = "bootui")]
    let bootui_shutdown = Arc::clone(&bootui_server);
    #[cfg(feature = "bootui")]
    let bootui_startup = Arc::clone(&bootui_server);
    let on_shutdown_requested = move |reason| {
        #[cfg(feature = "scheduler")]
        scheduler_shutdown.request_shutdown();
        #[cfg(feature = "bootui")]
        if let Some(server) = bootui_shutdown
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_mut()
        {
            server.request_shutdown();
        }
        resources_shutdown.request_shutdown(reason);
    };
    let extension_config = config.clone();
    let extension_profile = profile.clone();
    // A function that runs when the server is ready can fail. The application
    // then stops with that error.
    let ready_failure = Arc::new(Mutex::new(None::<StartupError>));
    let (stop, stopped) = web::shutdown_channel();
    let ready_result = Arc::clone(&ready_failure);
    let ready = hooks.ready;
    let on_server_started = move || {
        tokio::spawn(async move {
            match run_hooks(ready).await {
                // The channel stays open until the server ends.
                Ok(()) => std::future::pending().await,
                Err(error) => {
                    *ready_result.lock().unwrap_or_else(PoisonError::into_inner) = Some(error);
                    let _ = stop.request_with_reason(ShutdownReason::RuntimeFailure);
                }
            }
        });
        #[cfg(feature = "bootui")]
        match scafra_bootui::start_managed_with_config(&extension_config, &extension_profile) {
            Ok(server) => {
                *bootui_startup
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = server;
            }
            Err(_) => scafra_foundation::error!(
                error_kind = "bootui_configuration",
                "BootUI could not start with the configured policy"
            ),
        }
        let mut extensions =
            inventory::iter::<scafra_config::ConfiguredExtensionRegistration>().collect::<Vec<_>>();
        extensions.sort_by_key(|extension| extension.name);
        for extension in extensions {
            #[cfg(feature = "bootui")]
            if extension.name == "scafra-bootui" {
                continue;
            }
            (extension.start)(&extension_config, &extension_profile);
        }
    };
    #[cfg(feature = "actuator")]
    if config.actuator.is_enabled("metrics")
        && config.actuator.port.is_none()
        && !config.actuator.security.enabled
        && !is_secured(&config)
    {
        scafra_foundation::warn!(
            "everybody can read /metrics; set `actuator.port`, or `actuator.security` with a token"
        );
    }
    #[cfg(feature = "actuator")]
    let operations = match Operations::start(context, &config).await {
        Ok(operations) => operations,
        Err(error) => {
            roll_back(Some(&mut application), &*resources, policy).await;
            return Err(error);
        }
    };
    let options = router_options(&config);
    #[cfg(feature = "tls")]
    let (options, router) = with_tls(options, router, tls);
    let deadline = Deadline::new(policy, owns_process);
    let delay = Duration::from_secs(config.shutdown.readiness_delay_seconds);
    let shutdown = {
        let deadline = deadline.clone();
        let runtime = Arc::clone(context.runtime());
        async move {
            let reason = tokio::select! {
                reason = web::shutdown_signal() => reason,
                reason = stopped => Ok(reason),
            };
            deadline.begin();
            // Readiness turns off first. The server keeps answering while the
            // load balancer finds out.
            runtime.set_accepting(false);
            if matches!(reason, Ok(ShutdownReason::Signal)) && !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            runtime.stop();
            on_shutdown_requested(*reason.as_ref().unwrap_or(&ShutdownReason::RuntimeFailure));
            reason
        }
    };
    let (result, reason) = match web::serve_application_with_admission(
        address,
        deadline.drain_policy(delay),
        options,
        overflow_options(&config),
        config.server.listen_backlog,
        router,
        shutdown,
        Box::new(on_server_started),
    )
    .await
    {
        Ok(outcome) => (Ok(()), outcome.reason()),
        Err(error) => {
            let reason = server_shutdown_reason(&error);
            (Err(StartupError::from(error.into_web_error())), reason)
        }
    };
    // Its readiness says no until the last request is answered.
    #[cfg(feature = "actuator")]
    if let Some(operations) = operations {
        operations.stop().await;
    }
    let result = match ready_failure
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
    {
        Some(error) => Err(error),
        None => result,
    };
    // Bind/finalization failures return before the signal callback is polled.
    // Stop dispatch before notifying dependency owners, then join consumers.
    #[cfg(feature = "scheduler")]
    scheduler.shutdown_handle().request_shutdown();
    resources.request_shutdown(reason);
    #[cfg(feature = "bootui")]
    let result = {
        // Release the startup-only lock before awaiting the owned listener.
        let server = bootui_server
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        let cleanup = match server {
            Some(server) => server.shutdown().await.map_err(StartupError::from),
            None => Ok(()),
        };
        match (result, cleanup) {
            (Ok(()), cleanup) => cleanup,
            (Err(error), cleanup) => {
                if let Err(cleanup) = cleanup {
                    __private::log_cleanup_failure(&cleanup);
                }
                Err(error)
            }
        }
    };
    let cleanup = deadline
        .limit(async {
            #[cfg(feature = "scheduler")]
            scheduler.shutdown().await;
            let hooks = run_shutdown_hooks(hooks.shutdown).await;
            let policy = deadline.policy();
            let shutdown = application
                .shutdown_with(reason, policy)
                .map_err(StartupError::from)
                .and(hooks);
            let resource_shutdown = resources
                .shutdown(reason, policy)
                .await
                .map_err(StartupError::from);
            Ok((shutdown, resource_shutdown))
        })
        .await;
    let (shutdown, resource_shutdown) = match cleanup {
        Ok(results) => results,
        Err(error) => (Err(error), Ok(())),
    };
    match (result, shutdown, resource_shutdown) {
        (Err(error), app_cleanup, resource_cleanup) => {
            if let Err(cleanup) = app_cleanup {
                __private::log_cleanup_failure(&cleanup);
            }
            if let Err(cleanup) = resource_cleanup {
                __private::log_cleanup_failure(&cleanup);
            }
            Err(error)
        }
        (Ok(()), Err(error), resource_cleanup) => {
            if let Err(cleanup) = resource_cleanup {
                __private::log_cleanup_failure(&cleanup);
            }
            Err(error)
        }
        (Ok(()), Ok(()), Err(error)) => Err(error),
        (Ok(()), Ok(()), Ok(())) => Ok(()),
    }
}

#[cfg(all(feature = "actuator", feature = "security"))]
fn is_secured(config: &ScafraConfig) -> bool {
    config.security.enabled && !config.security.is_permitted("/metrics")
}

#[cfg(all(feature = "actuator", not(feature = "security")))]
fn is_secured(_: &ScafraConfig) -> bool {
    false
}

/// Opens the certificate before anything else starts.
#[cfg(feature = "tls")]
fn open_tls(config: &ScafraConfig) -> Result<Option<web::tls::Tls>, StartupError> {
    let Some((certificate, key)) = config.server.tls.files() else {
        return Ok(None);
    };
    if config.server.tls.http3 && !cfg!(feature = "http3") {
        return Err(StartupError::Config(crate::ConfigError::Validation(
            "server.tls.http3: add the feature `http3` of `scafra` in Cargo.toml".to_owned(),
        )));
    }
    let options = web::tls::TlsOptions {
        certificate: certificate.into(),
        key: key.into(),
        clients: config.server.tls.client_ca.as_ref().map(|file| {
            use scafra_config::ClientCertificates;
            web::tls::ClientOptions {
                signed_by: file.into(),
                required: config.server.tls.client_certificates != ClientCertificates::Optional,
            }
        }),
        http3: config.server.tls.http3.then_some(web::tls::Http3Options {
            public_port: config.server.tls.http3_public_port,
        }),
        reload: Duration::from_secs(config.server.tls.reload_seconds),
    };
    Ok(Some(
        web::tls::Tls::open(options).map_err(web::WebError::from)?,
    ))
}

/// Never answers without encryption when the settings ask for it.
#[cfg(not(feature = "tls"))]
fn open_tls(config: &ScafraConfig) -> Result<(), StartupError> {
    if config.server.tls.files().is_none() {
        return Ok(());
    }
    Err(StartupError::Config(crate::ConfigError::Validation(
        "server.tls: add the feature `tls` of `scafra` in Cargo.toml".to_owned(),
    )))
}

#[cfg(feature = "tls")]
fn with_tls(
    mut options: web::RouterOptions,
    router: Option<web::ApplicationRouter>,
    tls: Option<web::tls::Tls>,
) -> (web::RouterOptions, Option<web::ApplicationRouter>) {
    let Some(tls) = tls else {
        return (options, router);
    };
    let router = router.map(|router| match router {
        web::ApplicationRouter::Finalized(router) => {
            web::ApplicationRouter::Finalized(router.with_tls(tls.clone()))
        }
        router => router,
    });
    options.connection.tls = Some(tls);
    (options, router)
}

/// The operational endpoints on a port of their own.
#[cfg(feature = "actuator")]
struct Operations {
    shutdown: web::ShutdownHandle,
    task: tokio::task::JoinHandle<()>,
}

#[cfg(feature = "actuator")]
impl Operations {
    async fn start(
        context: &GraphContext,
        config: &ScafraConfig,
    ) -> Result<Option<Self>, StartupError> {
        let options = context.router_options()?;
        let router = web::separate_operational_router(&options)?;
        let (Some(router), Some(port)) = (router, config.actuator.port) else {
            return Ok(None);
        };
        let host = config
            .actuator
            .host
            .as_deref()
            .unwrap_or(&config.server.host);
        let ip = host
            .parse::<std::net::IpAddr>()
            .map_err(|error| StartupError::Address(error.to_string()))?;
        let address = std::net::SocketAddr::new(ip, port);
        let listener = web::listen_with_backlog(address, config.server.listen_backlog)
            .map_err(|source| web::WebError::Bind { address, source })?;
        startup!(%address, "operational endpoints have a port of their own");
        let (shutdown, signal) = web::shutdown_channel();
        let policy = ShutdownPolicy::new(Duration::from_secs(1), true);
        let router = router.with_overflow(overflow_options(config));
        let task = tokio::spawn(async move {
            let served =
                web::serve_finalized_listener_with_shutdown(listener, router, signal, policy);
            if served.await.is_err() {
                scafra_foundation::error!("the port of the operational endpoints was closed");
            }
        });
        Ok(Some(Self { shutdown, task }))
    }

    async fn stop(self) {
        let _ = self.shutdown.request();
        let _ = self.task.await;
    }
}

/// A browser sees why the last change could not be built, instead of the
/// version before it. Other clients get that version and a header.
#[cfg(debug_assertions)]
fn show_build_errors(router: web::ApplicationRouter) -> web::ApplicationRouter {
    use axum::response::IntoResponse;
    let web::ApplicationRouter::Finalized(router) = router else {
        return router;
    };
    let Some(file) = std::env::var_os(scafra_dev::BUILD_ERRORS).map(std::path::PathBuf::from)
    else {
        return web::ApplicationRouter::Finalized(router);
    };
    let show = move |request: axum::extract::Request, next: axum::middleware::Next| {
        let file = file.clone();
        async move {
            let Ok(errors) = tokio::fs::read_to_string(file).await else {
                return next.run(request).await;
            };
            let from_browser = request
                .headers()
                .get(axum::http::header::ACCEPT)
                .and_then(|accept| accept.to_str().ok())
                .is_some_and(|accept| accept.contains("text/html"));
            let mut response = if from_browser {
                (
                    axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                    axum::response::Html(scafra_dev::error_page(&errors)),
                )
                    .into_response()
            } else {
                next.run(request).await
            };
            response.headers_mut().insert(
                "x-scafra-build",
                axum::http::HeaderValue::from_static("failed"),
            );
            response
        }
    };
    web::ApplicationRouter::Finalized(
        router.map(|router| router.layer(axum::middleware::from_fn(show))),
    )
}

fn print_startup_banner(config: &ScafraConfig, loader: &ConfigLoader, profile: &str) {
    let color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    if !config.startup.show_config {
        println!(
            "\n  {} {}\n",
            paint("Scafra", "36;1", color),
            paint(env!("CARGO_PKG_VERSION"), "37", color)
        );
        return;
    }
    #[cfg(feature = "actuator")]
    let endpoints = config.actuator.enabled_endpoints();
    #[cfg(not(feature = "actuator"))]
    let endpoints: Vec<&str> = Vec::new();
    let endpoints = if endpoints.is_empty() {
        "none".to_owned()
    } else {
        endpoints.join(", ")
    };
    let logo = [
        "  ███████╗ ██████╗  █████╗ ███████╗██████╗  █████╗ ",
        "  ██╔════╝██╔════╝ ██╔══██╗██╔════╝██╔══██╗██╔══██╗",
        "  ███████╗██║      ███████║█████╗  ██████╔╝███████║",
        "  ╚════██║██║      ██╔══██║██╔══╝  ██╔══██╗██╔══██║",
        "  ███████║╚██████╗ ██║  ██║██║     ██║  ██║██║  ██║",
        "  ╚══════╝ ╚═════╝ ╚═╝  ╚═╝╚═╝     ╚═╝  ╚═╝╚═╝  ╚═╝",
    ];
    let logo = logo
        .iter()
        .map(|line| paint(line, "38;2;255;107;53;1", color))
        .collect::<Vec<_>>()
        .join("\n");
    let scheme = if config.server.tls.files().is_some() {
        "https"
    } else {
        "http"
    };
    let label = |value: &str| paint(value, "38;5;208;1", color);
    println!(
        "\n{}\n\n  {} {}\n  {}       {}\n  {}       {}\n  {}      {}\n  {}    {}\n  {}     {}\n",
        logo,
        label("Scafra"),
        paint(env!("CARGO_PKG_VERSION"), "37", color),
        label("server"),
        paint(
            &if config.server.host.contains(':') {
                format!("{scheme}://[{}]:{}", config.server.host, config.server.port)
            } else {
                format!("{scheme}://{}:{}", config.server.host, config.server.port)
            },
            "37",
            color
        ),
        label("config"),
        paint(
            &loader.configuration_root().display().to_string(),
            "37",
            color
        ),
        label("profile"),
        paint(profile, "35", color),
        label("log level"),
        paint(&config.logging.level.to_string(), "38;5;208", color),
        label("actuator"),
        paint(&endpoints, "37", color),
    );
}

fn paint(value: &str, code: &str, enabled: bool) -> String {
    if enabled {
        format!("\x1b[{}m{}\x1b[0m", code, value)
    } else {
        value.to_owned()
    }
}

/// Builds HTTP integration settings from the already validated application config.
#[doc(hidden)]
#[allow(clippy::needless_update)]
pub fn router_options(config: &ScafraConfig) -> web::RouterOptions {
    web::RouterOptions {
        #[cfg(feature = "actuator")]
        actuator: config.actuator.clone(),
        #[cfg(feature = "security")]
        security: config.security.clone(),
        max_request_body_bytes: config.server.max_request_body_bytes,
        connection: web::ConnectionOptions {
            header_read_timeout: std::time::Duration::from_secs(
                config.server.header_read_timeout_seconds,
            ),
            idle_timeout: std::time::Duration::from_secs(config.server.idle_timeout_seconds),
            max_connections: config.server.max_connections,
            max_header_bytes: config.server.max_header_bytes,
            http1_keep_alive: config.server.http1_keep_alive,
            http1_max_headers: config.server.http1_max_headers,
            http2_max_concurrent_streams: config.server.http2_max_concurrent_streams,
            // Opened when the server starts, because it can fail.
            ..web::ConnectionOptions::default()
        },
        request_timeout: config
            .server
            .request_timeout_seconds
            .map(std::time::Duration::from_secs),
        problem_details: config.server.error_format == scafra_config::ErrorFormat::Problem,
        security_headers: config.server.security_headers,
        compression: config.server.compression,
        cors: cors_layer(&config.server.cors),
        // The configuration has been validated.
        rate_limit: config
            .server
            .rate_limit
            .as_deref()
            .and_then(|rate| rate.parse::<scafra_foundation::Rate>().ok())
            .map(|rate| web::RateLimit::new(rate.requests, rate.per)),
        trusted_proxies: config
            .server
            .trusted_proxies
            .iter()
            .filter_map(|proxy| proxy.parse().ok())
            .collect(),
        socket_origins: config.server.cors.allowed_origins.clone(),
        versioning: versioning(config),
        #[cfg(feature = "openapi")]
        documentation: config.openapi.is_enabled().then(|| web::Documentation {
            path: config.openapi.path.clone(),
            docs_path: config.openapi.docs_path.clone(),
            info: document_info(config, "API", "0.0.0"),
        }),
        ..Default::default()
    }
}

/// What the server does with connections over `server.max_connections`.
#[doc(hidden)]
pub fn overflow_options(config: &ScafraConfig) -> web::OverflowOptions {
    let server = &config.server;
    let mut overflow = web::OverflowOptions::default();
    overflow.reject = server.reject_overflow;
    overflow.max_connections = server.max_overflow_connections;
    overflow.retry_after = Duration::from_secs(server.overflow_retry_after_seconds);
    overflow.timeout = Duration::from_secs(server.overflow_timeout_seconds);
    overflow
}

/// The configuration has been validated, so nothing is left out here.
pub(crate) fn versioning(config: &ScafraConfig) -> web::Versioning {
    use scafra_config::{day_in_seconds, VersionSource};
    let versioning = &config.server.versioning;
    web::Versioning {
        strategy: match versioning.by {
            VersionSource::Path => web::VersionStrategy::Path,
            VersionSource::Header => web::VersionStrategy::Header(
                axum::http::HeaderName::from_bytes(versioning.name().as_bytes())
                    .unwrap_or(axum::http::HeaderName::from_static("x-api-version")),
            ),
            VersionSource::Query => web::VersionStrategy::Query(versioning.name().to_owned()),
            VersionSource::MediaType => web::VersionStrategy::MediaType,
        },
        default: versioning.default,
        deprecated: versioning
            .deprecated
            .iter()
            .map(|version| web::Deprecation {
                version: version.version,
                since: day_in_seconds(&version.since).unwrap_or_default(),
                sunset: version.sunset.as_deref().and_then(day_in_seconds),
                link: version.link.clone(),
            })
            .collect(),
    }
}

#[cfg(feature = "openapi")]
pub(crate) fn document_info(
    config: &ScafraConfig,
    name: &str,
    version: &str,
) -> web::openapi::DocumentInfo {
    let text =
        |value: &Option<String>, other: &str| value.clone().unwrap_or_else(|| other.to_owned());
    web::openapi::DocumentInfo {
        spec: match config.openapi.spec {
            scafra_config::OpenApiSpec::V3_1 => web::openapi::SpecVersion::V3_1,
            scafra_config::OpenApiSpec::V3_2 => web::openapi::SpecVersion::V3_2,
        },
        title: text(&config.openapi.title, name),
        version: text(&config.openapi.version, version),
        #[cfg(feature = "security")]
        bearer: accepts_bearer(&config.security),
        #[cfg(not(feature = "security"))]
        bearer: false,
        #[cfg(feature = "security")]
        basic: config.security.enabled && config.security.basic.username.is_some(),
        #[cfg(not(feature = "security"))]
        basic: false,
    }
}

#[cfg(all(feature = "openapi", feature = "security"))]
fn accepts_bearer(security: &SecurityConfig) -> bool {
    security.enabled && (security.jwt.enabled || security.bearer_token.is_some())
}

/// `None` when no other site may call the application.
fn cors_layer(cors: &scafra_config::CorsConfig) -> Option<web::tower_http::cors::CorsLayer> {
    use axum::http::{HeaderName, HeaderValue, Method};
    use web::tower_http::cors::{AllowOrigin, CorsLayer};

    // The configuration has been validated. A value that still cannot be used
    // is left out, which allows less.
    fn parse<T: std::str::FromStr>(values: &[String]) -> Vec<T> {
        values
            .iter()
            .filter_map(|value| value.parse().ok())
            .collect()
    }
    if cors.allowed_origins.is_empty() {
        return None;
    }
    let origins = if cors.allowed_origins.iter().any(|origin| origin == "*") {
        AllowOrigin::any()
    } else {
        AllowOrigin::list(parse::<HeaderValue>(&cors.allowed_origins))
    };
    Some(
        CorsLayer::new()
            .allow_origin(origins)
            .allow_methods(parse::<Method>(&cors.allowed_methods))
            .allow_headers(parse::<HeaderName>(&cors.allowed_headers))
            .expose_headers(parse::<HeaderName>(&cors.exposed_headers))
            .allow_credentials(cors.allow_credentials)
            .max_age(Duration::from_secs(cors.max_age_seconds)),
    )
}
