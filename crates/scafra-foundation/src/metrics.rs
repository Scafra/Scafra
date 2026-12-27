//! Measurements of one application.
//!
//! Names and labels follow the semantic conventions of OpenTelemetry, such as
//! `http.server.request.duration` with `http.route`. [`Metrics::render`] writes
//! them in the Prometheus text format, and [`Metrics::snapshot`] hands them to
//! an exporter.
//!
//! Label values must come from fixed names and route templates, never from
//! request data. A measurement that gets too many combinations anyway counts
//! the rest together, so a mistake cannot exhaust the memory.

use std::{
    borrow::Borrow,
    collections::{BTreeMap, HashMap},
    fmt::Write as _,
    hash::{BuildHasherDefault, Hash, Hasher},
    sync::{
        atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering},
        Arc, Mutex, PoisonError, RwLock,
    },
    time::Duration,
};

/// Upper bounds in seconds, as recommended by the OpenTelemetry conventions.
pub const BUCKETS: [f64; 14] = [
    0.005, 0.01, 0.025, 0.05, 0.075, 0.1, 0.25, 0.5, 0.75, 1.0, 2.5, 5.0, 7.5, 10.0,
];

/// Combinations of labels that one measurement can have.
const MAX_SERIES: usize = 2_000;

/// The label on what is counted together above [`MAX_SERIES`].
const OVERFLOW: &str = "otel.metric.overflow";

type Labels = Vec<(&'static str, String)>;

/// Labels as the key of a map. Labels that somebody else owns find them too, so
/// a measurement that has been made before copies no text.
#[derive(PartialEq, Eq)]
struct Key(Labels);

/// A quick way from labels to their place. The labels are names in the program
/// and not text of a client, and [`MAX_SERIES`] bounds what a bad spread costs.
#[derive(Default)]
struct Quick(u64);

impl Hasher for Quick {
    fn write(&mut self, bytes: &[u8]) {
        let (words, rest) = bytes.as_chunks::<8>();
        words
            .iter()
            .for_each(|word| self.write_u64(u64::from_le_bytes(*word)));
        let mut last = [0; 8];
        last[..rest.len()].copy_from_slice(rest);
        self.write_u64(u64::from_le_bytes(last));
    }

    fn write_u8(&mut self, value: u8) {
        self.write_u64(value.into());
    }

    fn write_u64(&mut self, value: u64) {
        let product = u128::from(self.0 ^ value ^ 0x9e37_79b9_7f4a_7c15) * 0xd6e8_feb8_6659_fd93;
        self.0 = (product as u64) ^ (product >> 64) as u64;
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

trait Pairs {
    fn length(&self) -> usize;
    fn pair(&self, index: usize) -> (&'static str, &str);
}

impl Pairs for Key {
    fn length(&self) -> usize {
        self.0.len()
    }

    fn pair(&self, index: usize) -> (&'static str, &str) {
        (self.0[index].0, &self.0[index].1)
    }
}

impl Pairs for &[(&'static str, &str)] {
    fn length(&self) -> usize {
        self.len()
    }

    fn pair(&self, index: usize) -> (&'static str, &str) {
        self[index]
    }
}

impl<'a> dyn Pairs + 'a {
    fn pairs(&self) -> impl Iterator<Item = (&'static str, &str)> {
        (0..self.length()).map(|index| self.pair(index))
    }
}

impl Hash for dyn Pairs + '_ {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.pairs().for_each(|pair| pair.hash(state));
    }
}

impl PartialEq for dyn Pairs + '_ {
    fn eq(&self, other: &Self) -> bool {
        self.pairs().eq(other.pairs())
    }
}

impl Eq for dyn Pairs + '_ {}

impl Hash for Key {
    fn hash<H: Hasher>(&self, state: &mut H) {
        (self as &dyn Pairs).hash(state);
    }
}

impl<'a> Borrow<dyn Pairs + 'a> for Key {
    fn borrow(&self) -> &(dyn Pairs + 'a) {
        self
    }
}

#[derive(Default)]
struct Series {
    /// The number of a counter, or of the recorded values of a histogram.
    count: AtomicU64,
    buckets: [AtomicU64; BUCKETS.len()],
    total_nanos: AtomicU64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Counter,
    Histogram,
}

struct Instrument {
    kind: Kind,
    help: &'static str,
    unit: &'static str,
    series: RwLock<HashMap<Key, Series, BuildHasherDefault<Quick>>>,
    full: AtomicBool,
}

impl Instrument {
    fn with_series(&self, labels: &[(&'static str, &str)], change: impl Fn(&Series)) {
        let found = self.series.read().unwrap_or_else(PoisonError::into_inner);
        if let Some(series) = found.get(&labels as &dyn Pairs) {
            return change(series);
        }
        drop(found);
        let mut series = self.series.write().unwrap_or_else(PoisonError::into_inner);
        let is_full = series.len() >= MAX_SERIES && !series.contains_key(&labels as &dyn Pairs);
        let key = if is_full {
            if !self.full.swap(true, Ordering::Relaxed) {
                tracing::warn!(
                    measurement = self.help,
                    "a measurement has too many combinations of labels, and the rest are counted together"
                );
            }
            vec![(OVERFLOW, "true".to_owned())]
        } else {
            let owned = |(name, value): &(&'static str, &str)| (*name, (*value).to_owned());
            labels.iter().map(owned).collect()
        };
        change(series.entry(Key(key)).or_default());
    }

    /// Always in the same order.
    fn points<T>(&self, value: impl Fn(&Series) -> T) -> Vec<Point<T>> {
        let series = self.series.read().unwrap_or_else(PoisonError::into_inner);
        let mut points = series
            .iter()
            .map(|(key, series)| Point {
                labels: key.0.clone(),
                value: value(series),
            })
            .collect::<Vec<_>>();
        points.sort_by(|one, other| one.labels.cmp(&other.labels));
        points
    }
}

/// A number that only grows.
#[derive(Clone)]
pub struct Counter(Arc<Instrument>);

impl Counter {
    /// Adds to the counter with these labels.
    pub fn add(&self, amount: u64, labels: &[(&'static str, &str)]) {
        self.0.with_series(labels, |series| {
            series.count.fetch_add(amount, Ordering::Relaxed);
        });
    }
}

/// How long something takes.
#[derive(Clone)]
pub struct Histogram(Arc<Instrument>);

impl Histogram {
    /// Records how long something took.
    pub fn record(&self, duration: Duration, labels: &[(&'static str, &str)]) {
        let seconds = duration.as_secs_f64();
        let bucket = BUCKETS.iter().position(|bound| seconds <= *bound);
        let nanos = u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX);
        self.0.with_series(labels, |series| {
            if let Some(bucket) = bucket {
                series.buckets[bucket].fetch_add(1, Ordering::Relaxed);
            }
            series.total_nanos.fetch_add(nanos, Ordering::Relaxed);
            series.count.fetch_add(1, Ordering::Relaxed);
        });
    }
}

struct NamedGauge {
    name: &'static str,
    help: &'static str,
    labels: Labels,
    read: Box<dyn Fn() -> f64 + Send + Sync>,
}

/// Measurements of one application.
pub struct Metrics {
    instruments: RwLock<BTreeMap<&'static str, Arc<Instrument>>>,
    gauges: Mutex<Vec<NamedGauge>>,
    in_flight: AtomicI64,
    requests: Histogram,
    #[cfg(feature = "clock")]
    guards: crate::resilience::Guards,
}

impl Default for Metrics {
    fn default() -> Self {
        let requests = Arc::new(Instrument {
            kind: Kind::Histogram,
            help: "Time to process a request.",
            unit: "s",
            series: RwLock::default(),
            full: AtomicBool::new(false),
        });
        Self {
            instruments: RwLock::new(BTreeMap::from([(
                "http.server.request.duration",
                Arc::clone(&requests),
            )])),
            gauges: Mutex::default(),
            in_flight: AtomicI64::new(0),
            requests: Histogram(requests),
            #[cfg(feature = "clock")]
            guards: crate::resilience::Guards::default(),
        }
    }
}

impl std::fmt::Debug for Metrics {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Metrics").finish_non_exhaustive()
    }
}

/// Counts a request as active until it is dropped, also when it is cancelled.
pub struct InFlight(Arc<Metrics>);

impl Drop for InFlight {
    fn drop(&mut self) {
        self.0.in_flight.fetch_sub(1, Ordering::Relaxed);
    }
}

/// One value with its labels.
#[derive(Debug, Clone, PartialEq)]
pub struct Point<T> {
    /// Each label with its value.
    pub labels: Vec<(&'static str, String)>,
    /// The number.
    pub value: T,
}

/// How values are spread.
#[derive(Debug, Clone, PartialEq)]
pub struct HistogramPoint {
    /// Values in each of [`BUCKETS`], and one for those above the last.
    pub buckets: Vec<u64>,
    /// How many there are.
    pub count: u64,
    /// All of them together.
    pub sum: f64,
}

/// The numbers of a metric.
#[derive(Debug, Clone, PartialEq)]
pub enum MetricData {
    /// A number that only grows.
    Counter(Vec<Point<u64>>),
    /// A number that goes up and down.
    Gauge(Vec<Point<f64>>),
    /// How values are spread.
    Histogram(Vec<Point<HistogramPoint>>),
}

/// One measurement as it is now.
#[derive(Debug, Clone, PartialEq)]
pub struct MetricFamily {
    /// The name, such as `http.server.request.duration`.
    pub name: &'static str,
    /// What it measures.
    pub help: &'static str,
    /// The unit, such as `s` or `{request}`.
    pub unit: &'static str,
    /// The numbers.
    pub data: MetricData,
}

impl Metrics {
    /// Counts a request that is being answered, until the result is dropped.
    pub fn start_request(self: &Arc<Self>) -> InFlight {
        self.in_flight.fetch_add(1, Ordering::Relaxed);
        InFlight(Arc::clone(self))
    }

    /// `route` must be the template, for example `/orders/{id}`.
    pub fn record_request(
        &self,
        method: &'static str,
        route: &str,
        status: u16,
        duration: Duration,
    ) {
        let digits = [status / 100 % 10, status / 10 % 10, status % 10]
            .map(|digit| b'0' + u8::try_from(digit).unwrap_or_default());
        self.requests.record(
            duration,
            &[
                ("http.request.method", method),
                ("http.route", route),
                (
                    "http.response.status_code",
                    std::str::from_utf8(&digits).unwrap_or_default(),
                ),
            ],
        );
    }

    /// What protects a function or a service of this application. The first
    /// policy for a name wins.
    #[cfg(feature = "clock")]
    pub fn guard(
        &self,
        name: &'static str,
        policy: crate::resilience::Policy,
    ) -> Arc<crate::resilience::Guard> {
        self.guards.guard(name, policy, self)
    }

    #[cfg(feature = "clock")]
    pub(crate) const fn guards(&self) -> &crate::resilience::Guards {
        &self.guards
    }

    /// A counter named as `orders.placed`. The same name gives the same
    /// counter.
    pub fn counter(&self, name: &'static str, help: &'static str) -> Counter {
        Counter(self.instrument(name, help, "", Kind::Counter))
    }

    /// Durations under a name such as `orders.import.duration`.
    pub fn histogram(&self, name: &'static str, help: &'static str) -> Histogram {
        Histogram(self.instrument(name, help, "s", Kind::Histogram))
    }

    fn instrument(
        &self,
        name: &'static str,
        help: &'static str,
        unit: &'static str,
        kind: Kind,
    ) -> Arc<Instrument> {
        let mut instruments = self
            .instruments
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        let new = || {
            Arc::new(Instrument {
                kind,
                help,
                unit,
                series: RwLock::default(),
                full: AtomicBool::new(false),
            })
        };
        let instrument = Arc::clone(instruments.entry(name).or_insert_with(new));
        if instrument.kind == kind {
            return instrument;
        }
        tracing::error!(
            name,
            "a counter and a duration have the same name, and one of them is not measured"
        );
        new()
    }

    /// Adds a value that is read each time the metrics are collected.
    pub fn register_gauge(
        &self,
        name: &'static str,
        help: &'static str,
        labels: &[(&'static str, &str)],
        read: impl Fn() -> f64 + Send + Sync + 'static,
    ) {
        self.gauges
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(NamedGauge {
                name,
                help,
                labels: labels
                    .iter()
                    .map(|(name, value)| (*name, (*value).to_owned()))
                    .collect(),
                read: Box::new(read),
            });
    }

    /// Every measurement as it is now.
    pub fn snapshot(&self) -> Vec<MetricFamily> {
        let gauge = |name, help, points| MetricFamily {
            name,
            help,
            unit: "",
            data: MetricData::Gauge(points),
        };
        let mut families = vec![gauge(
            "http.server.active_requests",
            "Requests being processed.",
            vec![Point {
                labels: Vec::new(),
                value: self.in_flight.load(Ordering::Relaxed).max(0) as f64,
            }],
        )];
        for (name, instrument) in self
            .instruments
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
        {
            let data = match instrument.kind {
                Kind::Counter => MetricData::Counter(
                    instrument.points(|series| series.count.load(Ordering::Relaxed)),
                ),
                Kind::Histogram => MetricData::Histogram(instrument.points(histogram_point)),
            };
            families.push(MetricFamily {
                name,
                help: instrument.help,
                unit: instrument.unit,
                data,
            });
        }
        for registered in self
            .gauges
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
        {
            let point = Point {
                labels: registered.labels.clone(),
                value: (registered.read)(),
            };
            let family = families
                .iter_mut()
                .find(|family| family.name == registered.name);
            match family.map(|family| &mut family.data) {
                Some(MetricData::Gauge(points)) => points.push(point),
                Some(_) => {}
                None => families.push(gauge(registered.name, registered.help, vec![point])),
            }
        }
        families
    }

    /// Writes every measurement in the Prometheus text format, version 0.0.4.
    ///
    /// Dots become underscores, and names end with their unit:
    /// `http_server_request_duration_seconds`.
    pub fn render(&self) -> String {
        let mut output = String::new();
        header(
            &mut output,
            "scafra_up",
            "gauge",
            "The application is running.",
        );
        output.push_str("scafra_up 1\n");
        for family in self.snapshot() {
            let mut name = family.name.replace(['.', '-'], "_");
            if family.unit == "s" {
                name.push_str("_seconds");
            }
            match family.data {
                MetricData::Counter(points) => {
                    name.push_str("_total");
                    header(&mut output, &name, "counter", family.help);
                    for point in points {
                        let labels = render_labels(&point.labels, None);
                        let _ = writeln!(output, "{name}{labels} {}", point.value);
                    }
                }
                MetricData::Gauge(points) => {
                    header(&mut output, &name, "gauge", family.help);
                    for point in points {
                        let labels = render_labels(&point.labels, None);
                        let _ = writeln!(output, "{name}{labels} {}", point.value);
                    }
                }
                MetricData::Histogram(points) => {
                    header(&mut output, &name, "histogram", family.help);
                    for point in points {
                        render_histogram(&mut output, &name, &point);
                    }
                }
            }
        }
        output
    }
}

fn histogram_point(series: &Series) -> HistogramPoint {
    let mut buckets = series
        .buckets
        .iter()
        .map(|bucket| bucket.load(Ordering::Relaxed))
        .collect::<Vec<_>>();
    let inside = buckets.iter().sum::<u64>();
    // The parts are read one at a time while others are being written.
    let count = series.count.load(Ordering::Relaxed).max(inside);
    buckets.push(count - inside);
    HistogramPoint {
        buckets,
        count,
        sum: series.total_nanos.load(Ordering::Relaxed) as f64 / 1_000_000_000.0,
    }
}

fn render_histogram(output: &mut String, name: &str, point: &Point<HistogramPoint>) {
    let mut cumulative = 0;
    for (bound, count) in BUCKETS.iter().zip(&point.value.buckets) {
        cumulative += count;
        let labels = render_labels(&point.labels, Some(&bound.to_string()));
        let _ = writeln!(output, "{name}_bucket{labels} {cumulative}");
    }
    let infinity = render_labels(&point.labels, Some("+Inf"));
    let labels = render_labels(&point.labels, None);
    let HistogramPoint { count, sum, .. } = point.value;
    let _ = writeln!(
        output,
        "{name}_bucket{infinity} {count}\n{name}_sum{labels} {sum}\n{name}_count{labels} {count}"
    );
}

fn header(output: &mut String, name: &str, kind: &str, help: &str) {
    let _ = writeln!(output, "# HELP {name} {help}\n# TYPE {name} {kind}");
}

fn render_labels(labels: &[(&'static str, String)], bound: Option<&str>) -> String {
    let labels = labels
        .iter()
        .map(|(name, value)| (name.replace(['.', '-'], "_"), value.as_str()))
        .chain(bound.map(|bound| ("le".to_owned(), bound)))
        .map(|(name, value)| {
            let value = value
                .replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('\n', "\\n");
            format!("{name}=\"{value}\"")
        })
        .collect::<Vec<_>>()
        .join(",");
    if labels.is_empty() {
        labels
    } else {
        format!("{{{labels}}}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_are_counted_by_route_and_buckets_are_cumulative() {
        let metrics = Arc::new(Metrics::default());
        metrics.record_request("GET", "/orders/{id}", 200, Duration::from_millis(4));
        metrics.record_request("GET", "/orders/{id}", 200, Duration::from_millis(40));
        metrics.record_request("GET", "/orders/{id}", 200, Duration::from_secs(60));
        metrics.record_request("GET", "/orders/{id}", 404, Duration::from_millis(1));
        let active = metrics.start_request();
        metrics.register_gauge("pool.size", "Size.", &[("pool", "main")], || 3.0);
        metrics
            .counter("orders.placed", "Orders.")
            .add(2, &[("kind", "gift")]);
        let text = metrics.render();
        let of = |status: u16| {
            format!("http_request_method=\"GET\",http_route=\"/orders/{{id}}\",http_response_status_code=\"{status}\"")
        };
        let ok = of(200);
        for line in [
            format!("http_server_request_duration_seconds_bucket{{{ok},le=\"0.005\"}} 1"),
            format!("http_server_request_duration_seconds_bucket{{{ok},le=\"10\"}} 2"),
            format!("http_server_request_duration_seconds_bucket{{{ok},le=\"+Inf\"}} 3"),
            format!("http_server_request_duration_seconds_count{{{ok}}} 3"),
            format!(
                "http_server_request_duration_seconds_count{{{}}} 1",
                of(404)
            ),
            "http_server_active_requests 1".to_owned(),
            "pool_size{pool=\"main\"} 3".to_owned(),
            "orders_placed_total{kind=\"gift\"} 2".to_owned(),
        ] {
            assert!(
                text.lines().any(|candidate| candidate == line),
                "{line}\n{text}"
            );
        }
        drop(active);
        assert!(metrics.render().contains("http_server_active_requests 0"));
    }

    #[test]
    fn labels_from_requests_cannot_fill_the_memory() {
        let metrics = Metrics::default();
        let counter = metrics.counter("visits", "Visits.");
        for visitor in 0..MAX_SERIES + 500 {
            counter.add(1, &[("visitor", &visitor.to_string())]);
        }
        let text = metrics.render();
        assert!(text.contains("visits_total{otel_metric_overflow=\"true\"} 500"));
        assert!(text.lines().count() < MAX_SERIES + 20);
    }
}
