//! Everything that `docs/guide.md` shows, in one application that is compiled
//! and tested. `scripts/guide-code.py` copies what stands between `// [name]`
//! and `// [/name]` into the guide.

// Most of it is only used by the tests.
#![cfg_attr(not(test), allow(dead_code))]

mod agents;
mod calls;
mod components;
mod data;
mod documents;
mod events;
mod hooks;
mod languages;
mod library;
mod live;
mod messages;
mod metrics;
mod pages;
mod prices;
mod products;
mod repeated;
mod reports;
mod routes;
mod settings;
mod stock;
mod work;

// [modules]
#[scafra::main(modules(greeting_kit))]
async fn main() {}
// [/modules]

#[cfg(test)]
mod tests;
