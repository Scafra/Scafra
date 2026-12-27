//! Hidden token adapters used by generated code.
#[cfg(feature = "web")]
#[doc(hidden)]
#[macro_export]
macro_rules! __scafra_if_web { ($($tokens:tt)*) => { $($tokens)* }; }
#[cfg(not(feature = "web"))]
#[doc(hidden)]
#[macro_export]
macro_rules! __scafra_if_web {
    ($($tokens:tt)*) => {};
}
#[cfg(all(feature = "actuator", feature = "security"))]
#[doc(hidden)]
#[macro_export]
macro_rules! __scafra_if_integrations { ($($tokens:tt)*) => { $($tokens)* }; }
#[cfg(not(all(feature = "actuator", feature = "security")))]
#[doc(hidden)]
#[macro_export]
macro_rules! __scafra_if_integrations {
    ($($tokens:tt)*) => {};
}
#[cfg(feature = "web")]
#[doc(hidden)]
#[macro_export]
macro_rules! __scafra_require_web { ($($tokens:tt)*) => { $($tokens)* }; }
#[cfg(not(feature = "web"))]
#[doc(hidden)]
#[macro_export]
macro_rules! __scafra_require_web {
    ($($tokens:tt)*) => {
        compile_error!("this Scafra API requires the `web` Cargo feature");
    };
}
#[cfg(feature = "openapi")]
#[doc(hidden)]
#[macro_export]
macro_rules! __scafra_if_openapi { ($($tokens:tt)*) => { $($tokens)* }; }
#[cfg(not(feature = "openapi"))]
#[doc(hidden)]
#[macro_export]
macro_rules! __scafra_if_openapi {
    ($($tokens:tt)*) => {};
}
#[cfg(feature = "data")]
#[doc(hidden)]
#[macro_export]
macro_rules! __scafra_if_data { ($($tokens:tt)*) => { $($tokens)* }; }
#[cfg(not(feature = "data"))]
#[doc(hidden)]
#[macro_export]
macro_rules! __scafra_if_data {
    ($($tokens:tt)*) => {};
}
#[cfg(feature = "data")]
#[doc(hidden)]
#[macro_export]
macro_rules! __scafra_require_data { ($($tokens:tt)*) => { $($tokens)* }; }
#[cfg(not(feature = "data"))]
#[doc(hidden)]
#[macro_export]
macro_rules! __scafra_require_data {
    ($($tokens:tt)*) => {
        compile_error!("this Scafra API requires a database: select the `postgres`, `mysql` or `sqlite` Cargo feature");
    };
}
#[cfg(feature = "worker")]
#[doc(hidden)]
#[macro_export]
macro_rules! __scafra_require_worker { ($($tokens:tt)*) => { $($tokens)* }; }
#[cfg(not(feature = "worker"))]
#[doc(hidden)]
#[macro_export]
macro_rules! __scafra_require_worker {
    ($($tokens:tt)*) => {
        compile_error!("this Scafra API requires the `worker` Cargo feature");
    };
}

#[cfg(feature = "jobs")]
#[doc(hidden)]
#[macro_export]
macro_rules! __scafra_require_jobs { ($($tokens:tt)*) => { $($tokens)* }; }
#[cfg(not(feature = "jobs"))]
#[doc(hidden)]
#[macro_export]
macro_rules! __scafra_require_jobs {
    ($($tokens:tt)*) => {
        compile_error!(
            "`#[scheduled]` requires the `jobs` Cargo feature; `scafra add jobs` selects it"
        );
    };
}

#[cfg(feature = "security")]
#[doc(hidden)]
#[macro_export]
macro_rules! __scafra_require_security {
    ($written:literal) => {};
}
#[cfg(not(feature = "security"))]
#[doc(hidden)]
#[macro_export]
macro_rules! __scafra_require_security {
    ($written:literal) => {
        compile_error!(concat!(
            "`",
            $written,
            "` needs a logged-in user and requires the `security` Cargo feature; `scafra add security` selects it"
        ));
    };
}

#[cfg(all(feature = "jobs", feature = "data"))]
#[doc(hidden)]
#[macro_export]
macro_rules! __scafra_require_queue { ($($tokens:tt)*) => { $($tokens)* }; }
#[cfg(not(all(feature = "jobs", feature = "data")))]
#[doc(hidden)]
#[macro_export]
macro_rules! __scafra_require_queue {
    ($($tokens:tt)*) => {
        compile_error!(
            "`#[job]` saves its work in a database, and requires the `jobs` Cargo feature and one of `postgres`, `mysql` and `sqlite`"
        );
    };
}

/// Makes the module it is written in a part of the application with a public
/// side.
///
/// Other modules can use what this module declares or re-exports, and nothing
/// from its submodules. The build stops when they do. Name a submodule to open
/// it: `scafra::boundary!(events);`.
///
/// ```ignore
/// // src/orders.rs
/// scafra::boundary!();
///
/// pub mod service; // for Scafra, which makes the components
/// pub use service::OrderService; // for the other modules
/// ```
#[macro_export]
macro_rules! boundary {
    ($($open:ident),* $(,)?) => {};
}
