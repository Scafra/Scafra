//! What can be booked, and how many seats are left.

scafra::boundary!();

pub mod routes;
pub mod store;

pub use store::{Course, Seats};
