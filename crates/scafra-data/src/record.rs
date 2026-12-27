use std::{
    future::Future,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use scafra_foundation::{
    activity::{Activity, Statement},
    metrics::Histogram,
};
use sqlx::SqlStr;

use crate::{Db, Driver};

tokio::task_local! {
    static RECORDER: Arc<Mutex<Vec<RecordedQuery>>>;
}

/// A statement that ran. It holds no values, only their places.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedQuery {
    /// The statement, without its values.
    pub sql: String,
    /// How long it took.
    pub duration: Duration,
}

/// Runs work and lists the statements of its repositories, in the order they
/// ended.
///
/// ```ignore
/// let (orders, queries) = record_queries(service.orders_with_lines()).await;
/// assert!(queries.len() <= 2);
/// ```
///
/// Statements that you run on [`Db::acquire`](crate::Db::acquire) yourself are
/// not part of it.
pub async fn record_queries<F: Future>(work: F) -> (F::Output, Vec<RecordedQuery>) {
    let recorder = Arc::new(Mutex::new(Vec::new()));
    let output = RECORDER.scope(Arc::clone(&recorder), work).await;
    let queries = std::mem::take(&mut *recorder.lock().unwrap_or_else(PoisonError::into_inner));
    (output, queries)
}

/// Describes one statement for tests, the Dev UI, traces and metrics.
pub(crate) struct Measure {
    started: Instant,
    /// The text, when somebody wants it.
    sql: Option<String>,
    span: tracing::Span,
    histogram: Option<Histogram>,
    system: &'static str,
    operation: &'static str,
}

impl Measure {
    pub(crate) fn start<D: Driver>(db: &Db<D>, sql: &SqlStr) -> Self {
        let text = sql.as_str();
        let wanted = RECORDER.try_with(|_| ()).is_ok() || Activity::is_followed();
        let system = D::DIALECT.system();
        let (operation, table) = describe(text);
        let span = tracing::trace_span!(
            target: "scafra::trace",
            "sql",
            otel.name = %[operation, table].join(" ").trim_end(),
            otel.kind = "client",
            otel.status_code = tracing::field::Empty,
            db.system.name = system,
            db.operation.name = operation,
            db.collection.name = table,
            // The values are not part of the text.
            db.query.text = text,
            db.response.status_code = tracing::field::Empty,
            error.type = tracing::field::Empty,
        );
        Self {
            started: Instant::now(),
            sql: wanted.then(|| text.to_owned()),
            span,
            histogram: db.durations().cloned(),
            system,
            operation,
        }
    }

    pub(crate) fn end<T>(self, result: Result<T, sqlx::Error>) -> Result<T, sqlx::Error> {
        let duration = self.started.elapsed();
        let failure = result.as_ref().err().map(kind);
        if let Some(kind) = &failure {
            self.span.record("otel.status_code", "error");
            self.span.record("error.type", &**kind);
        }
        if let Some(histogram) = &self.histogram {
            let labels = [
                ("db.system.name", self.system),
                ("db.operation.name", self.operation),
                ("error.type", failure.as_deref().unwrap_or_default()),
            ];
            let known = if failure.is_some() { 3 } else { 2 };
            histogram.record(duration, &labels[..known]);
        }
        if let Some(sql) = self.sql {
            Activity::note(|| Statement {
                sql: sql.clone(),
                duration,
                failed: failure.is_some(),
            });
            let _ = RECORDER.try_with(|recorder| {
                recorder
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(RecordedQuery { sql, duration });
            });
        }
        result
    }
}

/// The code of the database, such as `23505`, or what went wrong before it.
fn kind(error: &sqlx::Error) -> String {
    match error {
        sqlx::Error::Database(error) => error
            .code()
            .map_or_else(|| "database".to_owned(), std::borrow::Cow::into_owned),
        sqlx::Error::Io(_) => "io".to_owned(),
        sqlx::Error::PoolTimedOut => "pool_timeout".to_owned(),
        sqlx::Error::Encode(_) | sqlx::Error::Decode(_) => "conversion".to_owned(),
        _ => "_OTHER".to_owned(),
    }
}

/// What a statement does, and to which table. It is a guess from the words,
/// for the name of a span only.
fn describe(sql: &str) -> (&'static str, &str) {
    let mut words = sql.split_whitespace();
    let first = words.next().unwrap_or_default();
    let known = |word: &str| {
        [
            "SELECT", "INSERT", "UPDATE", "DELETE", "WITH", "CREATE", "MERGE",
        ]
        .into_iter()
        .find(|known| word.eq_ignore_ascii_case(known))
    };
    let Some(operation) = known(first) else {
        return ("OTHER", "");
    };
    let before = match operation {
        "INSERT" | "MERGE" => "into",
        "UPDATE" => "update",
        "SELECT" | "DELETE" => "from",
        _ => return (operation, ""),
    };
    let table = if before == "update" {
        words.next()
    } else {
        words
            .by_ref()
            .find(|word| word.eq_ignore_ascii_case(before))
            .and_then(|_| words.next())
    };
    let table = table.unwrap_or_default().trim_matches(['"', '`', ';', ')']);
    let is_name = |table: &str| {
        table
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.'))
    };
    (operation, if is_name(table) { table } else { "" })
}

#[cfg(test)]
mod tests {
    use super::describe;

    #[test]
    fn a_statement_gets_a_short_name() {
        assert_eq!(
            describe("select id from \"orders\" where id = $1"),
            ("SELECT", "orders")
        );
        assert_eq!(
            describe("insert into a.b (c) values (?)"),
            ("INSERT", "a.b")
        );
        assert_eq!(describe("UPDATE `stock` set n = ?"), ("UPDATE", "stock"));
        assert_eq!(describe("delete from x"), ("DELETE", "x"));
        assert_eq!(describe("select count(*) from (select 1)"), ("SELECT", ""));
        assert_eq!(describe("pragma foreign_keys"), ("OTHER", ""));
    }
}
