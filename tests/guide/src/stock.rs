// [boundary]
// src/stock.rs
scafra::boundary!();

pub mod shelf; // Scafra reaches the components in it
pub use shelf::Shelves; // other modules reach this
                        // [/boundary]
