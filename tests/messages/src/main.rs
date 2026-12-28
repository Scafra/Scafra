//! A shop saves orders, and a warehouse reserves what was ordered.

mod papers;
mod shop;
mod stock;
mod warehouse;

// An application has one of them among its ordinary dependencies, where Scafra
// finds it. This one has all three, so it must say which.
#[cfg_attr(feature = "kafka", scafra::main(modules(scafra_messaging_kafka)))]
#[cfg_attr(feature = "nats", scafra::main(modules(scafra_messaging_nats)))]
#[cfg_attr(feature = "amqp", scafra::main(modules(scafra_messaging_amqp)))]
#[cfg_attr(
    not(any(feature = "kafka", feature = "nats", feature = "amqp")),
    scafra::main
)]
async fn main() {}

#[cfg(test)]
mod tests;

/// The same code against a real server: `cargo test --features kafka`.
#[cfg(all(test, any(feature = "kafka", feature = "nats", feature = "amqp")))]
mod broker_tests;
