use std::{
    error::Error,
    sync::{mpsc, Arc, Mutex},
};

use super::*;

const NODES: &[GraphNodeDescriptor] = &[
    GraphNodeDescriptor {
        provider: "service",
        output: "Service",
        source: "services.rs:2",
        kind: GraphNodeKind::Service,
    },
    GraphNodeDescriptor {
        provider: "bean",
        output: "Bean",
        source: "beans.rs:2",
        kind: GraphNodeKind::Bean,
    },
];

struct Hook;

impl LifecycleHook for Hook {
    fn name(&self) -> &'static str {
        "test-hook"
    }

    fn on_start(&self, _: &ApplicationContext) -> Result<(), String> {
        Ok(())
    }

    fn on_shutdown(&self, _: &ApplicationContext) -> Result<(), String> {
        Ok(())
    }
}

struct RecordingHook {
    name: &'static str,
    order: u32,
    source: &'static str,
    events: Arc<Mutex<Vec<&'static str>>>,
    start_error: Option<&'static str>,
    shutdown_error: Option<&'static str>,
}

impl LifecycleHook for RecordingHook {
    fn name(&self) -> &'static str {
        self.name
    }

    fn metadata(&self) -> scafra_foundation::PhaseMetadata {
        scafra_foundation::PhaseMetadata::new(
            scafra_foundation::Phase::Startup,
            self.name,
            self.order,
            self.source,
        )
    }

    fn on_start(&self, _: &ApplicationContext) -> Result<(), String> {
        self.events
            .lock()
            .expect("event log should not be poisoned")
            .push(self.name);
        self.start_error
            .map_or(Ok(()), |error| Err(error.to_owned()))
    }

    fn on_shutdown(&self, _: &ApplicationContext) -> Result<(), String> {
        self.events
            .lock()
            .expect("event log should not be poisoned")
            .push(self.name);
        self.shutdown_error
            .map_or(Ok(()), |error| Err(error.to_owned()))
    }
}

fn recording_hook(
    name: &'static str,
    order: u32,
    source: &'static str,
    events: &Arc<Mutex<Vec<&'static str>>>,
) -> RecordingHook {
    RecordingHook {
        name,
        order,
        source,
        events: Arc::clone(events),
        start_error: None,
        shutdown_error: None,
    }
}

#[test]
fn lifecycle_is_explicit_and_ordered() {
    let mut application = Application::new(ApplicationContext::default()).with_hook(Hook);
    assert_eq!(application.state(), LifecycleState::Created);
    application.start().unwrap();
    assert_eq!(application.state(), LifecycleState::Running);
    application.shutdown().unwrap();
    assert_eq!(application.state(), LifecycleState::Stopped);
}

struct DropSignal(mpsc::Sender<()>);

impl Drop for DropSignal {
    fn drop(&mut self) {
        let _ = self.0.send(());
    }
}

struct ResourceHook(Mutex<Option<DropSignal>>);

impl LifecycleHook for ResourceHook {
    fn name(&self) -> &'static str {
        "resource-hook"
    }

    fn on_start(&self, _: &ApplicationContext) -> Result<(), String> {
        Ok(())
    }

    fn on_shutdown(&self, _: &ApplicationContext) -> Result<(), String> {
        self.0
            .lock()
            .map_err(|_| "resource lock was poisoned".to_owned())?
            .take();
        Ok(())
    }
}

#[test]
fn shutdown_releases_resources_owned_by_lifecycle_hooks() {
    let (released_sender, released_receiver) = mpsc::channel();
    let resource = DropSignal(released_sender);
    let mut application = Application::new(ApplicationContext::default())
        .with_hook(ResourceHook(Mutex::new(Some(resource))));

    application.start().expect("the resource hook should start");
    assert!(matches!(
        released_receiver.try_recv(),
        Err(mpsc::TryRecvError::Empty)
    ));

    application
        .shutdown()
        .expect("the resource hook should shut down cleanly");
    assert_eq!(
        released_receiver.try_recv(),
        Ok(()),
        "the hook should release its resource as part of shutdown"
    );
}

#[test]
fn lifecycle_sorts_hooks_and_shuts_down_in_reverse_order() {
    let events = Arc::new(Mutex::new(Vec::new()));
    let first = recording_hook("first", 0, "tests::first", &events);
    let mut second = recording_hook("second", 10, "tests::second", &events);
    second.order = 10;
    let third = recording_hook("third", 10, "tests::third", &events);
    let mut application = Application::new(ApplicationContext::default())
        .with_hook(third)
        .with_hook(first)
        .with_hook(second);

    application.start().expect("hooks should start");
    assert_eq!(
        *events.lock().expect("event log should not be poisoned"),
        vec!["first", "second", "third"]
    );
    application.shutdown().expect("hooks should shut down");
    assert_eq!(
        *events.lock().expect("event log should not be poisoned"),
        vec!["first", "second", "third", "third", "second", "first"]
    );
}

#[test]
fn startup_failure_rolls_back_successful_hooks_and_preserves_original_error() {
    let events = Arc::new(Mutex::new(Vec::new()));
    let first = recording_hook("first", 0, "tests::first", &events);
    let mut second = recording_hook("second", 1, "tests::second", &events);
    second.shutdown_error = Some("second rollback failed");
    let mut failed = recording_hook("failed", 2, "tests::failed", &events);
    failed.start_error = Some("startup failed");
    let mut application = Application::new(ApplicationContext::default())
        .with_hook(failed)
        .with_hook(first)
        .with_hook(second);

    let error = application.start().expect_err("startup should fail");
    assert_eq!(application.state(), LifecycleState::Created);
    assert_eq!(
        *events.lock().expect("event log should not be poisoned"),
        vec!["first", "second", "failed", "second", "first"]
    );
    let ScafraError::Lifecycle(LifecycleError::StartupFailure {
        reason,
        original,
        rollback_failures,
    }) = error
    else {
        panic!("expected structured startup failure");
    };
    assert_eq!(reason, scafra_foundation::ShutdownReason::StartupFailure);
    assert_eq!(original.phase(), scafra_foundation::Phase::Startup);
    assert_eq!(original.participant().name(), "failed");
    assert_eq!(original.message(), "startup failed");
    assert_eq!(rollback_failures.len(), 1);
    assert_eq!(
        rollback_failures[0].phase(),
        scafra_foundation::Phase::Shutdown
    );
    assert_eq!(rollback_failures[0].participant().name(), "second");
    assert_eq!(rollback_failures[0].message(), "second rollback failed");
}

#[test]
fn shutdown_attempts_every_hook_and_transitions_after_cleanup_failures() {
    let events = Arc::new(Mutex::new(Vec::new()));
    let mut first = recording_hook("first", 0, "tests::first", &events);
    first.shutdown_error = Some("first cleanup failed");
    let second = recording_hook("second", 1, "tests::second", &events);
    let mut third = recording_hook("third", 2, "tests::third", &events);
    third.shutdown_error = Some("third cleanup failed");
    let mut application = Application::new(ApplicationContext::default())
        .with_hook(third)
        .with_hook(first)
        .with_hook(second);
    application.start().expect("hooks should start");

    let policy = scafra_foundation::ShutdownPolicy::new(std::time::Duration::from_secs(4), false);
    let error = application
        .shutdown_with(scafra_foundation::ShutdownReason::Signal, policy)
        .expect_err("cleanup failures should be reported");
    assert_eq!(application.state(), LifecycleState::Stopped);
    assert_eq!(
        *events.lock().expect("event log should not be poisoned"),
        vec!["first", "second", "third", "third", "second", "first"]
    );
    let ScafraError::Lifecycle(LifecycleError::ShutdownFailure {
        reason,
        policy: actual_policy,
        failures,
    }) = error
    else {
        panic!("expected structured shutdown failure");
    };
    assert_eq!(reason, scafra_foundation::ShutdownReason::Signal);
    assert_eq!(actual_policy, policy);
    assert_eq!(
        failures
            .iter()
            .map(|failure| failure.participant().name())
            .collect::<Vec<_>>(),
        vec!["third", "first"]
    );
    assert!(matches!(
        application.shutdown(),
        Err(ScafraError::InvalidLifecycle {
            action: "shutdown",
            state: LifecycleState::Stopped,
        })
    ));
}

#[test]
fn invalid_and_duplicate_metadata_are_rejected_before_start() {
    struct InvalidHook;

    impl LifecycleHook for InvalidHook {
        fn name(&self) -> &'static str {
            "invalid-hook"
        }

        fn metadata(&self) -> scafra_foundation::PhaseMetadata {
            scafra_foundation::PhaseMetadata::new(
                scafra_foundation::Phase::Runtime,
                "different-name",
                0,
                "tests::invalid",
            )
        }

        fn on_start(&self, _: &ApplicationContext) -> Result<(), String> {
            panic!("invalid metadata must be rejected before start")
        }

        fn on_shutdown(&self, _: &ApplicationContext) -> Result<(), String> {
            Ok(())
        }
    }

    let error = Application::new(ApplicationContext::default())
        .with_hook(InvalidHook)
        .start()
        .expect_err("invalid metadata should fail startup");
    assert!(matches!(
        error,
        ScafraError::Lifecycle(LifecycleError::InvalidMetadata { .. })
    ));

    let events = Arc::new(Mutex::new(Vec::new()));
    let duplicate_a = recording_hook("duplicate", 0, "tests::duplicate", &events);
    let duplicate_b = recording_hook("duplicate", 0, "tests::duplicate", &events);
    let error = Application::new(ApplicationContext::default())
        .with_hook(duplicate_a)
        .with_hook(duplicate_b)
        .start()
        .expect_err("duplicate metadata should fail startup");
    assert!(matches!(
        error,
        ScafraError::Lifecycle(LifecycleError::DuplicateMetadata { .. })
    ));
    assert!(events
        .lock()
        .expect("event log should not be poisoned")
        .is_empty());
}

#[test]
fn graph_plan_is_deterministic_and_renders_order() {
    let descriptor = GraphDescriptor {
        nodes: NODES,
        edges: &[GraphEdgeDescriptor {
            consumer: "Service",
            dependency: "Bean",
            source: "services.rs:2",
        }],
    };

    let plan = descriptor.plan().unwrap();
    assert_eq!(
        plan.ordered_nodes()
            .map(|node| node.output)
            .collect::<Vec<_>>(),
        vec!["Bean", "Service"]
    );
    assert!(plan.render().contains("order: Bean Service"));
}

#[test]
fn graph_validation_reports_duplicate_missing_and_cycles() {
    let duplicate = GraphDescriptor {
        nodes: &[
            GraphNodeDescriptor {
                provider: "first",
                output: "Shared",
                source: "first.rs:1",
                kind: GraphNodeKind::Bean,
            },
            GraphNodeDescriptor {
                provider: "second",
                output: "Shared",
                source: "second.rs:1",
                kind: GraphNodeKind::Bean,
            },
        ],
        edges: &[],
    };
    assert!(duplicate
        .plan()
        .unwrap_err()
        .to_string()
        .contains("duplicate"));

    let missing = GraphDescriptor {
        nodes: NODES,
        edges: &[GraphEdgeDescriptor {
            consumer: "Service",
            dependency: "Missing",
            source: "services.rs:2",
        }],
    };
    assert!(missing
        .plan()
        .unwrap_err()
        .to_string()
        .contains("missing graph dependency `Missing`"));

    let cycle = GraphDescriptor {
        nodes: &[
            GraphNodeDescriptor {
                provider: "a",
                output: "A",
                source: "a.rs:1",
                kind: GraphNodeKind::Service,
            },
            GraphNodeDescriptor {
                provider: "b",
                output: "B",
                source: "b.rs:1",
                kind: GraphNodeKind::Service,
            },
        ],
        edges: &[
            GraphEdgeDescriptor {
                consumer: "A",
                dependency: "B",
                source: "a.rs:1",
            },
            GraphEdgeDescriptor {
                consumer: "B",
                dependency: "A",
                source: "b.rs:1",
            },
        ],
    };
    assert_eq!(
        cycle.plan().unwrap_err().to_string(),
        "graph contains a dependency cycle: A -> B -> A (declarations: a.rs:1, b.rs:1)"
    );

    let shared = GraphDescriptor {
        nodes: &[
            GraphNodeDescriptor {
                provider: "root",
                output: "Root",
                source: "root.rs:1",
                kind: GraphNodeKind::Bean,
            },
            GraphNodeDescriptor {
                provider: "first",
                output: "First",
                source: "first.rs:1",
                kind: GraphNodeKind::Service,
            },
            GraphNodeDescriptor {
                provider: "second",
                output: "Second",
                source: "second.rs:1",
                kind: GraphNodeKind::Service,
            },
        ],
        edges: &[
            GraphEdgeDescriptor {
                consumer: "First",
                dependency: "Root",
                source: "first.rs:1",
            },
            GraphEdgeDescriptor {
                consumer: "Second",
                dependency: "Root",
                source: "second.rs:1",
            },
        ],
    };
    assert_eq!(
        shared
            .plan()
            .unwrap()
            .ordered_nodes()
            .map(|node| node.output)
            .collect::<Vec<_>>(),
        vec!["Root", "First", "Second"]
    );
}

#[test]
fn graph_validation_reports_unknown_consumers_and_stable_disconnected_order() {
    let unknown_consumer = GraphDescriptor {
        nodes: NODES,
        edges: &[GraphEdgeDescriptor {
            consumer: "MissingConsumer",
            dependency: "Bean",
            source: "src/missing.rs:7",
        }],
    };
    assert_eq!(
            unknown_consumer.plan().unwrap_err().to_string(),
            "graph edge consumer `MissingConsumer` is not declared while resolving `Bean` at src/missing.rs:7"
        );

    const DISCONNECTED_NODES: &[GraphNodeDescriptor] = &[
        GraphNodeDescriptor {
            provider: "z_provider",
            output: "Zed",
            source: "src/z.rs:1",
            kind: GraphNodeKind::Service,
        },
        GraphNodeDescriptor {
            provider: "a_provider",
            output: "Alpha",
            source: "src/a.rs:1",
            kind: GraphNodeKind::Service,
        },
    ];
    let descriptor = GraphDescriptor {
        nodes: DISCONNECTED_NODES,
        edges: &[],
    };
    let plan = descriptor.plan().unwrap();
    assert_eq!(
        plan.ordered_nodes()
            .map(|node| node.output)
            .collect::<Vec<_>>(),
        vec!["Alpha", "Zed"]
    );
    assert_eq!(plan.render(), "graph:\n  node a_provider -> Alpha (Service) [src/a.rs:1]\n  node z_provider -> Zed (Service) [src/z.rs:1]\n  order: Alpha Zed\n");
}

#[test]
fn graph_planning_has_bounded_small_and_medium_startup_measurements() {
    const SMALL_BUDGET: std::time::Duration = std::time::Duration::from_millis(200);
    const MEDIUM_BUDGET: std::time::Duration = std::time::Duration::from_secs(1);

    for (label, node_count, budget) in [("small", 32, SMALL_BUDGET), ("medium", 256, MEDIUM_BUDGET)]
    {
        let measurement = measure_graph_planning(node_count);
        eprintln!(
                "graph startup {label}: nodes={node_count}, elapsed={elapsed:?}, threshold={budget:?}, report_bytes={report_bytes}",
                elapsed = measurement.elapsed,
                report_bytes = measurement.report_bytes,
            );
        assert!(
            measurement.elapsed < budget,
            "{label} graph startup exceeded {budget:?}: {:?}",
            measurement.elapsed
        );
    }
}

#[derive(Debug)]
struct PlanningMeasurement {
    elapsed: std::time::Duration,
    report_bytes: usize,
}

/// Keeps startup-planning timing evidence bounded and inspectable without
/// adding a benchmark dependency or a runtime performance API.
fn measure_graph_planning(node_count: usize) -> PlanningMeasurement {
    let descriptor = performance_descriptor(node_count);
    let started = std::time::Instant::now();
    let report = descriptor.plan().unwrap().render();
    PlanningMeasurement {
        elapsed: started.elapsed(),
        report_bytes: report.len(),
    }
}

fn performance_descriptor(node_count: usize) -> GraphDescriptor {
    let nodes = (0..node_count)
        .map(|index| GraphNodeDescriptor {
            provider: Box::leak(format!("provider_{index:04}").into_boxed_str()),
            output: Box::leak(format!("Node{index:04}").into_boxed_str()),
            source: "src/generated.rs:1",
            kind: GraphNodeKind::Service,
        })
        .collect::<Vec<_>>();
    let edges = (1..node_count)
        .map(|index| GraphEdgeDescriptor {
            consumer: Box::leak(format!("Node{index:04}").into_boxed_str()),
            dependency: Box::leak(format!("Node{:04}", index - 1).into_boxed_str()),
            source: "src/generated.rs:1",
        })
        .collect::<Vec<_>>();
    GraphDescriptor {
        nodes: Box::leak(nodes.into_boxed_slice()),
        edges: Box::leak(edges.into_boxed_slice()),
    }
}

#[derive(Debug, thiserror::Error)]
#[error("secret provider detail")]
struct SecretProviderError;

#[test]
fn provider_failure_redacts_underlying_error_by_default() {
    let error = GraphError::provider_failure(
        "database_config",
        GraphPhase::Construction,
        "src/config.rs:4",
        SecretProviderError,
    );
    let display = error.to_string();
    let debug = format!("{error:?}");
    assert!(display.contains("database_config"));
    assert!(display.contains("Construction"));
    assert!(!display.contains("secret provider detail"));
    assert!(!debug.contains("secret provider detail"));
    assert!(error.source().and_then(Error::source).is_some());

    let failure = match &error {
        GraphError::ProviderFailure(failure) => failure,
        _ => unreachable!("provider_failure must create a ProviderFailure"),
    };
    assert_eq!(failure.provider(), "database_config");
    assert_eq!(failure.phase(), GraphPhase::Construction);
    assert_eq!(failure.source_location(), "src/config.rs:4");
    assert!(error
        .source()
        .and_then(Error::source)
        .is_some_and(|source| source.is::<SecretProviderError>()));
}

#[test]
fn a_failure_can_be_read_without_its_text() {
    let events = Arc::new(Mutex::new(Vec::new()));
    let mut first = recording_hook("first", 0, "tests::first", &events);
    first.shutdown_error = Some("cannot close");
    let mut second = recording_hook("second", 1, "tests::second", &events);
    second.start_error = Some("cannot open");
    let mut application = Application::new(ApplicationContext::default())
        .with_hook(first)
        .with_hook(second);
    let error = application.start().expect_err("the second hook fails");
    let original = error.original_lifecycle_failure().expect("the first cause");
    assert_eq!(original.metadata().name(), "second");
    let shown = original.to_string();
    assert!(
        shown.contains("second") && shown.contains("tests::second"),
        "{shown}"
    );
    let cleanup = error.lifecycle_cleanup_failures();
    assert_eq!(cleanup.len(), 1);
    assert_eq!(cleanup[0].participant().name(), "first");
    let lifecycle = error.lifecycle().expect("a failure of the lifecycle");
    assert_eq!(
        lifecycle.reason(),
        Some(scafra_foundation::ShutdownReason::StartupFailure)
    );
    assert_eq!(lifecycle.policy(), None);
    assert_eq!(lifecycle.original_failure(), Some(original));

    // What failed at the start can be started again, and what stopped cannot.
    let mut application = Application::new(ApplicationContext::default()).with_hook(Hook);
    application.start().expect("it starts");
    let again = application.start().expect_err("it runs already");
    assert!(again.lifecycle().is_none() && again.original_lifecycle_failure().is_none());
    assert!(again.lifecycle_cleanup_failures().is_empty());
    assert!(again.to_string().contains("cannot start"), "{again}");
}

#[test]
fn failures_of_providers_keep_the_first_cause_and_what_could_not_be_closed() {
    let failure = |provider| {
        ProviderFailure::new(
            provider,
            GraphPhase::Construction,
            "src/a.rs:1",
            SecretProviderError,
        )
    };
    let closing = || ProviderFailure::cleanup_failure("pool", "src/pool.rs:2", SecretProviderError);
    let start = GraphError::startup_failure(failure("mail"), vec![closing()]);
    let original = start.original_provider_failure().expect("the first cause");
    assert_eq!(
        (original.provider(), original.operation()),
        ("mail", "construction")
    );
    assert_eq!(start.cleanup_failures().len(), 1);
    assert_eq!(start.cleanup_failures()[0].provider(), "pool");
    let shown = start.to_string();
    assert!(
        shown.contains("`mail`") && shown.contains("1 cleanup failure"),
        "{shown}"
    );

    let stop = GraphError::shutdown_failure(vec![closing(), closing()]);
    assert!(stop.original_provider_failure().is_none());
    assert_eq!(stop.cleanup_failures().len(), 2);
    let shown = format!("{stop} {stop:?} {}", stop.cleanup_failures()[0]);
    assert!(
        shown.contains("2 failure") && shown.contains("`pool`"),
        "{shown}"
    );
    assert!(!shown.contains("secret provider detail"), "{shown}");
}

/// Counts how often it is closed.
#[derive(Debug, Default)]
struct Connection(std::sync::atomic::AtomicUsize);

impl AsyncResource for Connection {
    type ShutdownError = std::convert::Infallible;

    async fn shutdown(
        &self,
        _: scafra_foundation::ShutdownReason,
        _: scafra_foundation::ShutdownPolicy,
    ) -> Result<(), Self::ShutdownError> {
        self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(())
    }
}

#[tokio::test]
async fn a_lazy_component_is_made_once_by_the_first_that_succeeds() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let made = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&made);
    let lazy = Lazy::new("connection", move || {
        let number = count.fetch_add(1, Ordering::Relaxed);
        async move {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            if number == 0 {
                return Err(BoxError::from("secret provider detail"));
            }
            Ok(Arc::new(Connection::default()))
        }
    });
    let stop = |lazy: Lazy<Connection>| async move {
        let policy = scafra_foundation::ShutdownPolicy::default();
        let reason = scafra_foundation::ShutdownReason::Signal;
        lazy.request_shutdown(reason);
        let Ok(()) = lazy.shutdown(reason, policy).await;
    };
    // Nothing to close, and closing does not make it.
    stop(lazy.clone()).await;
    assert_eq!(made.load(Ordering::Relaxed), 0);

    let error = lazy.get().await.expect_err("the first time fails");
    assert_eq!(error.provider, "connection");
    assert!(!error.to_string().contains("secret"), "{error}");
    assert!(lazy.created().is_none());

    let (left, right) = tokio::join!(lazy.get(), lazy.get());
    assert!(Arc::ptr_eq(
        &left.expect("made"),
        &right.expect("the same one")
    ));
    assert_eq!(made.load(Ordering::Relaxed), 2);
    stop(lazy.clone()).await;
    let connection = lazy.created().expect("it was made");
    assert_eq!(connection.0.load(Ordering::Relaxed), 1);
    assert!(format!("{lazy:?}").contains("created: true"));

    let ready = Lazy::ready(Arc::new(7));
    assert_eq!(*ready.get().await.expect("it exists"), 7);
}

#[test]
fn the_configuration_has_to_choose_exactly_one() {
    use crate::__private::check_choice;
    let choices = |smtp, log| {
        [
            ("smtp", "mail.kind = smtp", smtp),
            ("log", "mail.kind = log", log),
        ]
    };
    assert!(check_choice("Mailer", &choices(true, false), false).is_ok());
    assert!(check_choice("Mailer", &choices(false, false), true).is_ok());
    let none = check_choice("Mailer", &choices(false, false), false).expect_err("nothing");
    assert_eq!(
        none.to_string(),
        "the configuration selects no `Mailer`; the choices are \
         `smtp` when `mail.kind = smtp`, `log` when `mail.kind = log`"
    );
    let both = check_choice("Mailer", &choices(true, true), true).expect_err("two");
    assert!(
        both.to_string().contains("more than one `Mailer`"),
        "{both}"
    );
}

#[test]
fn modules_that_need_each_other_are_found() {
    let module = |name, uses| ModuleExplanation {
        name,
        source: "src/lib.rs:1",
        uses,
    };
    let explanation = |modules: Vec<ModuleExplanation>| GraphExplanation {
        components: &[],
        left_out: &[],
        modules: modules.leak(),
    };
    let circle = explanation(vec![
        module("shop", &[("orders", "a.rs:1")]),
        module("orders", &[("stock", "b.rs:1"), ("billing", "b.rs:2")]),
        module("stock", &[]),
        module("billing", &[("orders", "c.rs:1")]),
    ]);
    assert_eq!(
        circle.module_cycle(),
        Some(vec!["orders", "billing", "orders"])
    );
    let line = explanation(vec![
        module("shop", &[("orders", "a.rs:1"), ("stock", "a.rs:2")]),
        module("orders", &[("stock", "b.rs:1")]),
        module("stock", &[]),
    ]);
    assert_eq!(line.module_cycle(), None);
}
