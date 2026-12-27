//! The modules behind HTTP.
//!
//! What goes over the wire is declared here, so a module can change its tables
//! without changing the API.

mod routes;
#[cfg(test)]
mod tests;

#[scafra::main]
async fn main() {}
