//! A module with a public side. `shelf` is internal, and the build stops when
//! another module uses it.

scafra::boundary!();

pub mod shelf;

pub use shelf::Shelves;
