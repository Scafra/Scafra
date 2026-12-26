//! Measurements of your own.
//!
//! [`Meter`] counts and times with labels that are types, so that a name, an
//! order number or an address can never become a label:
//!
//! ```ignore
//! #[derive(Labels)]
//! enum Channel { Shop, Web }
//!
//! #[derive(Labels)]
//! struct Sale { channel: Channel, member: bool }
//!
//! let sold = meter.counter::<Sale>("shop.orders.placed", "Orders that were placed.");
//! sold.add(1, Sale { channel: Channel::Web, member: true });
//! ```
//!
//! `#[timed]` and `#[counted]` measure a whole function.

use std::{
    future::Future,
    marker::PhantomData,
    sync::Arc,
    time::{Duration, Instant},
};

use crate::metrics::{Counter, Histogram, Metrics};

pub(crate) fn current() -> Option<Arc<Metrics>> {
    crate::current::application().map(|application| Arc::clone(application.metrics()))
}

/// A value of a label. `#[derive(Labels)]` writes it for an enum without
/// fields. There is none for text, because text can be anything.
#[diagnostic::on_unimplemented(
    message = "`{Self}` cannot be a label of a measurement",
    label = "it can have any number of values",
    note = "use `bool`, or an enum with `#[derive(Labels)]`; each new value of a label is a new series that is kept"
)]
pub trait LabelValue {
    /// The text in the metrics.
    fn label(&self) -> &'static str;
}

impl LabelValue for bool {
    fn label(&self) -> &'static str {
        if *self {
            "true"
        } else {
            "false"
        }
    }
}

/// The labels of one measurement. `#[derive(Labels)]` writes it for a struct
/// whose fields are labels, and for an enum, which is one label with the name of
/// the enum.
pub trait Labels {
    /// Each label with its value.
    fn labels(&self) -> Vec<(&'static str, &'static str)>;
}

impl Labels for () {
    fn labels(&self) -> Vec<(&'static str, &'static str)> {
        Vec::new()
    }
}

/// Makes counters and timers. Take it in a component, or in a route.
#[derive(Clone)]
pub struct Meter(Arc<Metrics>);

impl std::fmt::Debug for Meter {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Meter").finish_non_exhaustive()
    }
}

impl Meter {
    /// Makes metrics that belong to the application.
    pub fn new(metrics: Arc<Metrics>) -> Self {
        Self(metrics)
    }

    /// The same name gives the same counter. `help` is for the people who read
    /// the numbers.
    pub fn counter<L: Labels>(&self, name: &'static str, help: &'static str) -> CounterOf<L> {
        CounterOf(self.0.counter(name, help), PhantomData)
    }

    /// Durations, in seconds. The name ends with `.duration` by convention.
    pub fn timer<L: Labels>(&self, name: &'static str, help: &'static str) -> TimerOf<L> {
        TimerOf(self.0.histogram(name, help), PhantomData)
    }

    /// A number that goes up and down, such as the length of a queue. It is
    /// read each time somebody asks for the measurements.
    pub fn gauge(
        &self,
        name: &'static str,
        help: &'static str,
        read: impl Fn() -> f64 + Send + Sync + 'static,
    ) {
        self.0.register_gauge(name, help, &[], read);
    }
}

/// A number that only grows, for each combination of labels.
pub struct CounterOf<L>(Counter, PhantomData<fn(L)>);

impl<L> Clone for CounterOf<L> {
    fn clone(&self) -> Self {
        Self(self.0.clone(), PhantomData)
    }
}

impl<L: Labels> CounterOf<L> {
    /// Adds to the counter with these labels.
    pub fn add(&self, amount: u64, labels: L) {
        self.0.add(amount, &labels.labels());
    }
}

/// How long something takes, for each combination of labels.
pub struct TimerOf<L>(Histogram, PhantomData<fn(L)>);

impl<L> Clone for TimerOf<L> {
    fn clone(&self) -> Self {
        Self(self.0.clone(), PhantomData)
    }
}

impl<L: Labels> TimerOf<L> {
    /// Records how long something took.
    pub fn record(&self, duration: Duration, labels: L) {
        self.0.record(duration, &labels.labels());
    }

    /// Measures from now until [`Running::stop`]. Nothing is measured when it
    /// is dropped without that.
    pub fn start(&self) -> Running<'_, L> {
        Running(self, Instant::now())
    }
}

/// A clock that was started with `TimerOf::start`.
#[must_use = "call `stop` when the work is done"]
pub struct Running<'a, L>(&'a TimerOf<L>, Instant);

impl<L: Labels> Running<'_, L> {
    /// Records the time since the start.
    pub fn stop(self, labels: L) {
        self.0.record(self.1.elapsed(), labels);
    }
}

/// Lets the compiler know what the body of a function answers with.
#[doc(hidden)]
pub fn returning<T, F: Future<Output = T>>(work: F) -> F {
    work
}

/// One call of a function with `#[timed]` or `#[counted]`.
#[doc(hidden)]
pub struct Call {
    function: &'static str,
    started: Instant,
    timer: Option<&'static str>,
    counter: Option<&'static str>,
    outcome: &'static str,
}

#[doc(hidden)]
impl Call {
    pub fn timed(name: &'static str, function: &'static str) -> Self {
        Self::new(Some(name), None, function)
    }

    pub fn counted(name: &'static str, function: &'static str) -> Self {
        Self::new(None, Some(name), function)
    }

    fn new(
        timer: Option<&'static str>,
        counter: Option<&'static str>,
        function: &'static str,
    ) -> Self {
        Self {
            function,
            started: Instant::now(),
            timer,
            counter,
            // Kept when the function panics, or its caller stops waiting.
            outcome: "interrupted",
        }
    }

    pub fn finish(mut self, succeeded: bool) {
        self.outcome = if succeeded { "ok" } else { "error" };
    }
}

impl Drop for Call {
    fn drop(&mut self) {
        let Some(metrics) = current() else { return };
        let labels = [
            ("code.function.name", self.function),
            ("outcome", self.outcome),
        ];
        if let Some(name) = self.timer {
            let timer = metrics.histogram(name, "Time that a function takes.");
            timer.record(self.started.elapsed(), &labels);
        }
        if let Some(name) = self.counter {
            metrics
                .counter(name, "Calls of a function.")
                .add(1, &labels);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Sale(bool);

    impl Labels for Sale {
        fn labels(&self) -> Vec<(&'static str, &'static str)> {
            vec![("member", self.0.label())]
        }
    }

    #[tokio::test]
    async fn labels_are_types_and_calls_have_an_outcome() {
        let application = Arc::new(crate::AppRuntime::default());
        let metrics = Arc::clone(application.metrics());
        let meter = Meter::new(Arc::clone(&metrics));
        meter
            .counter::<Sale>("shop.sales", "Sales.")
            .add(2, Sale(true));
        let work = async {
            Call::timed("shop.work.duration", "shop::work").finish(true);
            Call::counted("shop.work", "shop::work").finish(false);
            drop(Call::counted("shop.work", "shop::work"));
        };
        crate::current::within(application, work).await;
        let text = metrics.render();
        assert!(
            text.contains("shop_sales_total{member=\"true\"} 2"),
            "{text}"
        );
        assert!(text.contains("outcome=\"error\"} 1"), "{text}");
        assert!(text.contains("outcome=\"interrupted\"} 1"), "{text}");
        assert!(text.contains("shop_work_duration_seconds_count{"), "{text}");
    }
}
