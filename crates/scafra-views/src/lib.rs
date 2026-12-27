#![forbid(unsafe_code)]
#![warn(missing_docs)]
//! Pages of HTML, and the forms on them.
//!
//! A page is a struct with a template. The compiler checks that the template
//! uses fields that exist, and every value is escaped.
//!
//! ```ignore
//! use askama::Template;
//! use scafra_views::View;
//!
//! #[derive(Template)]
//! #[template(path = "orders.html")]
//! struct OrdersPage {
//!     orders: Vec<Order>,
//! }
//!
//! #[get("/orders")]
//! async fn orders(orders: Arc<dyn Orders>) -> Result<View<OrdersPage>> {
//!     Ok(View(OrdersPage { orders: orders.latest().await? }))
//! }
//! ```
//!
//! The templates are in `templates/`, and are written as
//! [Askama](https://askama.readthedocs.io) describes.
//!
//! # Forms
//!
//! [`Submitted`] is what a person sent, also when it has mistakes. The same
//! page shows it again, with what was written and with an explanation at each
//! field:
//!
//! ```ignore
//! #[post("/orders")]
//! async fn create(form: Submitted<NewOrder>, orders: Arc<dyn Orders>) -> Result<Response> {
//!     let order = match form.accept() {
//!         Ok(order) => order,
//!         Err(form) => return Ok(View(NewOrderPage { form }).invalid()),
//!     };
//!     orders.insert(order.into()).await?;
//!     Ok(Redirect::to("/orders").into_response())
//! }
//! ```
//!
//! ```html
//! <label for="email">Mail</label>
//! <input id="email" type="email" {{ form.field("email") }}>
//! {{ form.error_text("email") }}
//! ```
//!
//! # HTMX
//!
//! [`Htmx`] tells whether a request wants only a part of the page, and answers
//! in the way that HTMX understands. A part is a block of the same template:
//!
//! ```ignore
//! #[derive(Template)]
//! #[template(path = "orders.html", block = "rows")]
//! struct OrderRows { orders: Vec<Order> }
//! ```

mod form;
mod htmx;
mod values;
mod view;

pub use askama::{self, Template};
pub use form::Submitted;
pub use htmx::Htmx;
pub use view::View;
