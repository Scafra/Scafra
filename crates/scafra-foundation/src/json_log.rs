//! Log lines as JSON. The fields of a span are written once, as text that goes
//! straight into each line, because every request has a span and few of them
//! write a line.

use std::{
    cell::RefCell,
    fmt::{self, Write},
    sync::atomic::{AtomicBool, Ordering},
};

use tracing::{
    field::{Field, Visit},
    Event, Subscriber,
};
use tracing_log::NormalizeEvent;
use tracing_subscriber::{
    field::RecordFields,
    fmt::{
        format::{FormatEvent, FormatFields, Writer},
        time::{FormatTime, SystemTime},
        FmtContext, FormattedFields,
    },
    layer::Context,
    registry::LookupSpan,
    Layer,
};

use crate::correlation::Correlation;

/// `"name":value,"name":value`
pub(crate) struct JsonFields;

/// One object for each event.
pub(crate) struct JsonLines;

/// What a line says about its request. It is kept as it is, and becomes text
/// when there is a line.
struct RequestFields {
    method: &'static str,
    route: Box<str>,
    correlation: Correlation,
}

impl RequestFields {
    fn write(&self, writer: &mut impl Write) -> fmt::Result {
        write!(writer, "\"method\":\"{}\",\"route\":", self.method)?;
        string(writer, &self.route)?;
        writer.write_str(",\"trace_id\":")?;
        string(writer, &self.correlation.trace_id)?;
        writer.write_str(",\"request_id\":")?;
        string(writer, &self.correlation.request_id)
    }
}

/// Whether the log of this process has [`Requests`].
static HAS_REQUESTS: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// The fields of the span that this thread is making.
    static NEW: RefCell<Option<RequestFields>> = const { RefCell::new(None) };
}

/// The span of a request.
#[doc(hidden)]
pub fn request_span(method: &'static str, route: &str, correlation: &Correlation) -> tracing::Span {
    if HAS_REQUESTS.load(Ordering::Relaxed) {
        let fields = RequestFields {
            method,
            route: route.into(),
            correlation: correlation.clone(),
        };
        NEW.with(|new| new.replace(Some(fields)));
        let span = tracing::info_span!(target: "scafra_web::observe", "request");
        NEW.with(RefCell::take);
        return span;
    }
    tracing::info_span!(
        target: "scafra_web::observe",
        "request",
        method,
        route,
        trace_id = %correlation.trace_id,
        request_id = %correlation.request_id,
    )
}

/// Keeps the fields of [`request_span`] with the span.
pub(crate) struct Requests;

impl Requests {
    pub(crate) fn new() -> Self {
        HAS_REQUESTS.store(true, Ordering::Relaxed);
        Self
    }
}

impl<S: Subscriber + for<'a> LookupSpan<'a>> Layer<S> for Requests {
    fn on_new_span(
        &self,
        _attributes: &tracing::span::Attributes<'_>,
        id: &tracing::span::Id,
        context: Context<'_, S>,
    ) {
        let fields = NEW.with(RefCell::take);
        if let (Some(fields), Some(span)) = (fields, context.span(id)) {
            span.extensions_mut().insert(fields);
        }
    }
}

struct Fields<'a, 'writer> {
    writer: &'a mut Writer<'writer>,
    separator: &'static str,
    result: fmt::Result,
}

impl Fields<'_, '_> {
    fn add(&mut self, field: &Field, value: impl FnOnce(&mut Writer<'_>) -> fmt::Result) {
        let name = field.name();
        // Added by the bridge from the crate `log`, which has them already.
        if self.result.is_err() || name.starts_with("log.") {
            return;
        }
        self.result = (|| {
            self.writer.write_str(self.separator)?;
            string(self.writer, name.strip_prefix("r#").unwrap_or(name))?;
            self.writer.write_char(':')?;
            value(self.writer)
        })();
        self.separator = ",";
    }
}

impl Visit for Fields<'_, '_> {
    fn record_f64(&mut self, field: &Field, value: f64) {
        self.add(field, |writer| {
            if value.is_finite() {
                write!(writer, "{value:?}")
            } else {
                writer.write_str("null")
            }
        });
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.add(field, |writer| write!(writer, "{value}"));
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.add(field, |writer| write!(writer, "{value}"));
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.add(field, |writer| write!(writer, "{value}"));
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        self.add(field, |writer| string(writer, value));
    }

    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        self.add(field, |writer| {
            writer.write_char('"')?;
            write!(Escaped(writer), "{value:?}")?;
            writer.write_char('"')
        });
    }
}

fn string(writer: &mut impl Write, text: &str) -> fmt::Result {
    writer.write_char('"')?;
    Escaped(writer).write_str(text)?;
    writer.write_char('"')
}

/// Writes text as the inside of a JSON string.
struct Escaped<'a, W>(&'a mut W);

impl<W: Write> Write for Escaped<'_, W> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let mut written = 0;
        for (place, byte) in text.bytes().enumerate() {
            if byte >= 0x20 && byte != b'"' && byte != b'\\' {
                continue;
            }
            self.0.write_str(&text[written..place])?;
            written = place + 1;
            match byte {
                b'"' => self.0.write_str("\\\"")?,
                b'\\' => self.0.write_str("\\\\")?,
                b'\n' => self.0.write_str("\\n")?,
                b'\r' => self.0.write_str("\\r")?,
                b'\t' => self.0.write_str("\\t")?,
                _ => write!(self.0, "\\u{byte:04x}")?,
            }
        }
        self.0.write_str(&text[written..])
    }
}

/// Most requests write no line, so a span without fields should cost nothing.
fn fields_are_missing(fields: &impl RecordFields) -> bool {
    struct Any(bool);
    impl Visit for Any {
        fn record_debug(&mut self, _field: &Field, _value: &dyn fmt::Debug) {
            self.0 = true;
        }
    }
    let mut any = Any(false);
    fields.record(&mut any);
    !any.0
}

impl<'writer> FormatFields<'writer> for JsonFields {
    fn format_fields<R: RecordFields>(
        &self,
        mut writer: Writer<'writer>,
        fields: R,
    ) -> fmt::Result {
        if fields_are_missing(&fields) {
            return Ok(());
        }
        // Most spans fit, so the text does not grow in small steps.
        let mut text = String::with_capacity(256);
        let mut visitor = Fields {
            writer: &mut Writer::new(&mut text),
            separator: "",
            result: Ok(()),
        };
        fields.record(&mut visitor);
        visitor.result?;
        writer.write_str(&text)
    }

    /// A value that is recorded again takes the place of the first.
    fn add_fields(
        &self,
        current: &'writer mut FormattedFields<Self>,
        fields: &tracing::span::Record<'_>,
    ) -> fmt::Result {
        let mut added = String::new();
        self.format_fields(Writer::new(&mut added), fields)?;
        let read = |text: &str| {
            serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&format!(
                "{{{text}}}"
            ))
        };
        let mut all = read(&current.fields).map_err(|_| fmt::Error)?;
        all.extend(read(&added).map_err(|_| fmt::Error)?);
        let text = serde_json::to_string(&all).map_err(|_| fmt::Error)?;
        current.fields = text[1..text.len() - 1].to_owned();
        Ok(())
    }
}

impl<S> FormatEvent<S, JsonFields> for JsonLines
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    fn format_event(
        &self,
        context: &FmtContext<'_, S, JsonFields>,
        mut writer: Writer<'_>,
        event: &Event<'_>,
    ) -> fmt::Result {
        let normalized = event.normalized_metadata();
        let metadata = normalized.as_ref().unwrap_or_else(|| event.metadata());
        writer.write_str("{\"timestamp\":\"")?;
        SystemTime.format_time(&mut writer)?;
        write!(writer, "\",\"level\":\"{}\"", metadata.level())?;
        let mut visitor = Fields {
            writer: &mut writer,
            separator: ",",
            result: Ok(()),
        };
        event.record(&mut visitor);
        visitor.result?;
        writer.write_str(",\"target\":")?;
        string(&mut writer, metadata.target())?;
        if let Some(span) = context.parent_span() {
            writer.write_str(",\"span\":{")?;
            let extensions = span.extensions();
            let request = extensions.get::<RequestFields>();
            let is_request = request.is_some();
            if let Some(request) = request {
                request.write(&mut writer)?;
                writer.write_char(',')?;
            }
            if let Some(fields) = extensions.get::<FormattedFields<JsonFields>>() {
                writer.write_str(&fields.fields)?;
                if !fields.fields.is_empty() {
                    writer.write_char(',')?;
                }
            }
            writer.write_str("\"name\":")?;
            string(&mut writer, span.name())?;
            writer.write_char('}')?;
            drop(extensions);
            // A span inside the request does not hide which request it is.
            for outer in span.scope().skip(1).filter(|_| !is_request) {
                if let Some(request) = outer.extensions().get::<RequestFields>() {
                    writer.write_str(",\"request\":{")?;
                    request.write(&mut writer)?;
                    writer.write_char('}')?;
                    break;
                }
            }
        }
        writer.write_str("}\n")
    }
}

#[cfg(test)]
mod tests {
    use std::{
        io,
        sync::{Arc, Mutex},
    };

    use super::*;

    #[derive(Clone, Default)]
    struct Memory(Arc<Mutex<Vec<u8>>>);

    impl io::Write for Memory {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_line_says_which_request_it_belongs_to() {
        use tracing_subscriber::layer::SubscriberExt;

        let memory = Memory::default();
        let writer = memory.clone();
        let lines = tracing_subscriber::fmt::layer()
            .fmt_fields(JsonFields)
            .event_format(JsonLines)
            .with_writer(move || writer.clone());
        let subscriber = tracing_subscriber::registry().with(Requests::new().and_then(lines));
        let correlation = Correlation::from_headers(None, Some("order-42"));
        tracing::subscriber::with_default(subscriber, || {
            let span = request_span("GET", "/a/{\"b\"}", &correlation);
            let _request = span.enter();
            tracing::info!("in the route");
            let inner = tracing::info_span!("inner", step = 1);
            let _inner = inner.enter();
            tracing::info!("in a span");
        });
        let text = String::from_utf8(memory.0.lock().unwrap().clone()).unwrap();
        let line = |number: usize| {
            let line = text.lines().nth(number).expect("a line");
            serde_json::from_str::<serde_json::Value>(line).expect(line)
        };
        let request = serde_json::json!({
            "method": "GET", "route": "/a/{\"b\"}", "name": "request",
            "trace_id": *correlation.trace_id, "request_id": "order-42",
        });
        assert_eq!(line(0)["span"], request);
        assert!(line(0).get("request").is_none());
        assert_eq!(
            line(1)["span"],
            serde_json::json!({"name": "inner", "step": 1})
        );
        assert_eq!(line(1)["request"]["trace_id"], *correlation.trace_id);
    }

    #[test]
    fn every_line_is_json_whatever_is_in_it() {
        let memory = Memory::default();
        let writer = memory.clone();
        let subscriber = tracing_subscriber::fmt()
            .fmt_fields(JsonFields)
            .event_format(JsonLines)
            .with_writer(move || writer.clone())
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!(nothing = f64::NAN, half = 0.5, "outside");
            let span = tracing::info_span!("order", id = 7, state = tracing::field::Empty);
            span.record("state", "new");
            span.record("state", "a \"quoted\"\\\n\u{1} name");
            let _entered = span.enter();
            let error = io::Error::other("line one\nline two æ");
            tracing::warn!(r#type = "x", ok = true, small = -3, %error, "it's {}", "\"done\"");
        });
        let text = String::from_utf8(memory.0.lock().unwrap().clone()).unwrap();
        let lines = text
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).expect(line))
            .collect::<Vec<_>>();
        assert_eq!(lines.len(), 2, "{text}");
        assert_eq!(lines[0]["message"], "outside");
        assert_eq!(lines[0]["half"], 0.5);
        assert!(lines[0]["nothing"].is_null() && lines[0].get("span").is_none());
        let line = &lines[1];
        assert!(line["timestamp"].as_str().unwrap().ends_with('Z'));
        assert_eq!(line["level"], "WARN");
        assert_eq!(line["message"], "it's \"done\"");
        assert_eq!(line["error"], "line one\nline two æ");
        assert_eq!((&line["type"], &line["ok"]), (&"x".into(), &true.into()));
        assert_eq!(line["small"], -3);
        assert_eq!(line["span"]["id"], 7);
        assert_eq!(line["span"]["state"], "a \"quoted\"\\\n\u{1} name");
        assert_eq!(line["span"]["name"], "order");
        assert_eq!(line["target"], module_path!());
    }
}
