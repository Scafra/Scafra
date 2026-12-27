//! OpenAPI 3.1 and 3.2 for Scafra applications.
//!
//! The route macros register a small function for each route. The function
//! looks at the argument and return types of the handler, so the description
//! follows the code. Types get a schema with `#[derive(Schema)]`.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod check;
mod document;
mod operation;
mod types;

pub use check::{check, Answer};
pub use document::{document, DocumentInfo, DocumentedRoute, SpecVersion, DOCS_PAGE};
pub use operation::Operation;
pub use schemars;
pub use types::{ApiInput, ApiOutput, ApiProblem};

/// Link-time record of one route, emitted by the route macros.
#[doc(hidden)]
pub struct RouteDocumentation {
    pub controller: &'static str,
    pub method: &'static str,
    pub prefix: &'static str,
    pub path: &'static str,
    /// The name of the function.
    pub handler: &'static str,
    /// Documentation comments of the handler.
    pub text: &'static [&'static str],
    pub describe: fn(&mut Operation<'_>),
}

inventory::collect!(RouteDocumentation);

/// Used by generated code.
#[doc(hidden)]
pub mod __private {
    pub use crate::types::probe;
    pub use inventory;
}
