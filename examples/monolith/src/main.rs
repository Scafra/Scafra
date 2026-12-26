//! Courses, bookings and invoices in one application with one database.
//!
//! Each module has an inside, which the build keeps the others out of. They know
//! each other in one direction only:
//!
//! ```text
//! letters ──> invoicing ──> bookings ──> courses
//! ```
//!
//! Something that happens in `bookings` reaches the modules on the left as an
//! event.

mod bookings;
mod courses;
mod invoicing;
mod letters;
#[cfg(test)]
mod tests;

#[scafra::main]
async fn main() {}
