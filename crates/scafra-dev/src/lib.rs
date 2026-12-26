//! What Scafra does for a developer and never in production.
//!
//! [`Container`] describes a service such as a database. The same description
//! is used while developing and in tests. [`BuildErrors`] shows why the last
//! change could not be built, and [`DevPort`] keeps the port open while the next
//! version starts.
//!
//! The facade calls this crate from debug builds only, so nothing of it is in
//! a release binary.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod build;
mod container;
mod port;

pub use build::{error_page, BuildErrors, ErrorServer, BUILD_ERRORS};
pub use container::{services, stop, Container, DevError, Endpoint, Service};
pub use port::{given, listening, DevPort};
