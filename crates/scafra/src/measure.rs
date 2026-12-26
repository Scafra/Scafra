//! Measurements of your own: `Meter`, `#[derive(Labels)]`, `#[timed]` and
//! `#[counted]`. They are part of `/metrics` and of what is sent with the
//! feature `telemetry`.

pub use scafra_foundation::measure::*;

use crate::__private::GraphContext;

#[doc(hidden)]
pub async fn default_meter(context: &GraphContext) -> Meter {
    Meter::new(std::sync::Arc::clone(context.runtime().metrics()))
}
