//! The audit log in the main database.

use std::{future::Future, pin::Pin};

use scafra_data::Driver;
use scafra_security::{AuditError, AuditEvent, AuditSink};

use serde_json::{json, Value};

use crate::{reports::Report, Db};

pub(crate) const TABLE: &str = "create table if not exists scafra_audit (
    at bigint not null,
    kind varchar(100) not null,
    user_name varchar(200),
    target varchar(200),
    detail text,
    client varchar(64),
    request text,
    request_id varchar(128)
);
create index scafra_audit_at on scafra_audit (at);
create index scafra_audit_user on scafra_audit (user_name)";

pub(crate) struct DatabaseAudit<D: Driver>(pub(crate) Db<D>);

fn short(text: &Option<String>) -> Option<String> {
    text.as_ref()
        .map(|text| text.chars().take(200).collect::<String>())
}

impl<D: Driver> AuditSink for DatabaseAudit<D> {
    fn record<'a>(
        &'a self,
        at: i64,
        event: &'a AuditEvent,
    ) -> Pin<Box<dyn Future<Output = Result<(), AuditError>> + Send + 'a>> {
        Box::pin(async move {
            self.0
                .statement(
                    "insert into scafra_audit \
                     (at, kind, user_name, target, detail, client, request, request_id) \
                     values (?, ?, ?, ?, ?, ?, ?, ?)",
                )
                .bind(at)
                .bind(&*event.kind)
                .bind(short(&event.user))
                .bind(short(&event.target))
                .bind(event.detail.clone())
                .bind(event.client.clone())
                .bind(event.request.clone())
                .bind(event.request_id.clone())
                // It happened, also when the transaction is undone.
                .independent()
                .execute()
                .await?;
            Ok(())
        })
    }
}

/// What happened last, for the people who run the application.
pub(crate) fn report<D: Driver>(database: Db<D>) -> Report {
    const LATEST: &str = "select at, kind, user_name, target, detail, client, request \
                          from scafra_audit order by at desc limit 200";
    Report::new("audit", "Audit log", move || {
        let database = database.clone();
        async move {
            let rows = database.statement(LATEST).independent().fetch_all().await;
            let describe = |row: &scafra_data::Fields<D>| {
                Ok::<_, crate::DataError>(json!({
                    "at": row.integer("at")?.div_euclid(1_000),
                    "kind": row.text("kind")?,
                    "user": row.optional_text("user_name")?,
                    "target": row.optional_text("target")?,
                    "detail": row.optional_text("detail")?,
                    "client": row.optional_text("client")?,
                    "request": row.optional_text("request")?,
                }))
            };
            let rows =
                rows.and_then(|rows| rows.iter().map(describe).collect::<Result<Value, _>>());
            rows.unwrap_or_else(|_| json!({"error": "the database did not answer"}))
        }
    })
}
