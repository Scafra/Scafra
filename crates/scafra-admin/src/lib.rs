//! Pages for the people who run an application: its data, its jobs and what
//! else it reports, also in production.
//!
//! ```ignore
//! #[provides]
//! fn admin(orders: Arc<dyn Orders>, lines: Arc<dyn Lines>) -> Admin {
//!     Admin::new()
//!         .with(
//!             Resource::new("orders", orders)
//!                 .columns(["id", "customer", "status"])
//!                 .validated()
//!                 .deletable_by(["owner"]),
//!         )
//!         .with(Resource::view_only("lines", lines))
//! }
//! ```
//!
//! Then sign in as a user with the role `admin`, and open `/admin`. The pages
//! need no script in the browser and nothing from another site.
//!
//! # What is there
//!
//! - A list for each resource, with search, order and pages. The fields with
//!   `#[search]` can be searched.
//! - A form that follows the type of the entity: numbers, choices, check boxes
//!   and text. `#[validate]` is checked, with [`Resource::validated`].
//! - Buttons of your own for a row, with [`Resource::action`].
//! - The queue, the scheduled jobs and other reports of the application, with
//!   what can be done there. `admin.reports` chooses them.
//!
//! Without a provider of [`Admin`], the pages have the reports only.
//!
//! # Who may do what
//!
//! | Role | |
//! |---|---|
//! | `admin.role`, which is `admin` | everything |
//! | `admin.viewer_role` | sees everything and changes nothing; nobody, unless it is set |
//!
//! A resource can name roles of its own with [`Resource::visible_to`],
//! [`Resource::editable_by`] and [`Resource::deletable_by`]. The pages do not
//! start without `security.enabled`.
//!
//! Every change is in the audit log with the user, the row and the names of the
//! fields that changed. A form that is sent from another site is refused.
//!
//! # What is never shown
//!
//! A field whose name has `password`, `secret`, `token` or `hash` in it is left
//! out, unless [`Resource::show`] names it. [`Resource::hide`] leaves out more.
//! A hidden field keeps its value when the row is changed.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod form;
mod pages;
pub mod resource;
pub mod routes;

pub use resource::{Admin, AdminError, Resource};

use scafra::{extension::Extension, prelude::*};
use serde::{Deserialize, Serialize};

/// The section `admin` of the configuration.
#[derive(Debug, Clone, Serialize, Deserialize, Config)]
#[config(prefix = "admin")]
#[serde(default, deny_unknown_fields)]
pub struct AdminSettings {
    /// The title of the pages. Otherwise the name of the application.
    pub title: Option<String>,
    /// Who may see and change everything.
    pub role: String,
    /// Who may see everything, and change nothing.
    pub viewer_role: Option<String>,
    /// The reports that have a page, by name. Those that the application does
    /// not have are left out.
    pub reports: Vec<String>,
    /// Where the button for signing out sends its form, such as `/logout`.
    pub logout_path: Option<String>,
}

impl Default for AdminSettings {
    fn default() -> Self {
        Self {
            title: None,
            role: "admin".to_owned(),
            viewer_role: None,
            reports: ["queue", "flows", "batches", "jobs", "flags", "audit"]
                .map(str::to_owned)
                .to_vec(),
            logout_path: None,
        }
    }
}

/// The reports only, unless the application provides its own.
#[provides(default)]
pub fn no_resources() -> Admin {
    Admin::new()
}

/// The resources have been checked.
#[doc(hidden)]
#[derive(Debug, Clone, Copy)]
pub struct Checked;

/// Finds mistakes in the resources before anybody opens a page.
#[provides(keep)]
pub fn check_resources(admin: Admin, extension: Extension) -> Checked {
    extension.before_start("admin", async move {
        admin
            .problem()
            .map_or(Ok(()), |problem| Err(problem.into()))
    });
    Checked
}

scafra::module!();
