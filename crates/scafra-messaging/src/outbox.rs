//! Messages in the database, and the task that sends them.

use std::{
    collections::HashSet,
    sync::{
        atomic::{AtomicI64, AtomicU64, Ordering},
        Arc,
    },
    time::Duration,
};

use scafra::{data::Dialect, extension::Extension, prelude::*};
use serde_json::{json, Value};
use tokio::sync::Notify;
use tracing::instrument::WithSubscriber;

use crate::{messages::Messages, BrokerError, Envelope};

/// The statements that make the tables for sending. `{bytes}` and `{text}`
/// depend on the database.
pub const OUTBOX: &str = "create table if not exists scafra_outbox (
    id varchar(100) not null primary key,
    position bigint not null,
    topic varchar(250) not null,
    message_key {text},
    headers {text} not null,
    body {bytes} not null,
    refused {text}
);
create index scafra_outbox_position on scafra_outbox (position);
create table if not exists scafra_outbox_sender (
    name varchar(20) not null primary key,
    locked_until bigint not null,
    locked_by varchar(100) not null
)";

/// The statement that makes the table for functions with `once`.
pub const INBOX: &str = "create table if not exists scafra_inbox (
    consumer varchar(200) not null,
    message_id varchar(100) not null,
    handled_at bigint not null,
    primary key (consumer, message_id)
)";

/// A sender that disappears lets others take over after this time.
const LEASE: i64 = 30_000;
/// Shorter than the lease, so two instances never send at the same time.
const LONGEST_SEND: Duration = Duration::from_secs(20);
const BATCH: usize = 100;

#[derive(Clone)]
pub(crate) struct Store(Arc<Shared>);

struct Shared {
    database: Db,
    /// Tells this instance from the others.
    instance: String,
    new: Notify,
    last_position: AtomicI64,
    waiting: Arc<AtomicU64>,
}

impl Store {
    pub(crate) async fn open(database: Db, extension: &Extension) -> Result<Self, DataError> {
        let (bytes, text) = match database.dialect() {
            Dialect::Postgres => ("bytea", "text"),
            Dialect::MySql => ("longblob", "longtext"),
            Dialect::Sqlite => ("blob", "text"),
        };
        let outbox = OUTBOX.replace("{bytes}", bytes).replace("{text}", text);
        extension.table(&database, "scafra_outbox", &outbox).await?;
        extension.table(&database, "scafra_inbox", INBOX).await?;
        let waiting = Arc::new(AtomicU64::new(0));
        let read = Arc::clone(&waiting);
        extension.metrics().register_gauge(
            "scafra.messages.outbox",
            "Messages that wait in the outbox.",
            &[],
            move || read.load(Ordering::Relaxed) as f64,
        );
        Ok(Self(Arc::new(Shared {
            database,
            instance: Envelope::new("", Vec::new()).id,
            new: Notify::new(),
            last_position: AtomicI64::new(0),
            waiting,
        })))
    }

    pub(crate) fn wake(&self) {
        self.0.new.notify_one();
    }

    /// Microseconds since 1970, and never the same twice in a process.
    fn position(&self, clock: &Clock) -> i64 {
        let now = clock.unix_millis().saturating_mul(1_000);
        let positions = &self.0.last_position;
        let mut last = positions.load(Ordering::Relaxed);
        loop {
            let next = now.max(last.saturating_add(1));
            match positions.compare_exchange_weak(last, next, Ordering::Relaxed, Ordering::Relaxed)
            {
                Ok(_) => return next,
                Err(other) => last = other,
            }
        }
    }

    /// Saves a message in the transaction that is open, if there is one.
    pub(crate) async fn save(&self, message: &Envelope, clock: &Clock) -> Result<(), DataError> {
        let headers = serde_json::to_string(&message.headers)
            .map_err(|error| DataError::Other(error.into()))?;
        self.0
            .database
            .statement(
                "insert into scafra_outbox (id, position, topic, message_key, headers, body) \
                 values (?, ?, ?, ?, ?, ?)",
            )
            .bind(message.id.as_str())
            .bind(self.position(clock))
            .bind(message.topic.as_str())
            .bind(message.key.clone())
            .bind(headers)
            .bind(message.body.as_slice())
            .execute()
            .await?;
        Ok(())
    }

    /// Whether the group sees this message for the first time. Asks in the open
    /// transaction, so the answer is undone with it.
    pub(crate) async fn is_new(
        &self,
        group: &str,
        id: &str,
        clock: &Clock,
    ) -> Result<bool, DataError> {
        let added = self
            .0
            .database
            .insert_if_missing(
                "scafra_inbox",
                "consumer, message_id, handled_at",
                "?, ?, ?",
            )
            .bind(group)
            .bind(id)
            .bind(clock.unix_millis())
            .execute()
            .await?;
        Ok(added == 1)
    }

    async fn count(&self, condition: &str) -> Result<i64, DataError> {
        let row = self
            .0
            .database
            .statement(format!(
                "select count(*) as messages from scafra_outbox where {condition}"
            ))
            .independent()
            .fetch_optional()
            .await?;
        row.map_or(Ok(0), |row| row.integer("messages"))
    }

    pub(crate) async fn waiting(&self) -> Result<i64, DataError> {
        let count = self.count("refused is null").await?;
        self.0
            .waiting
            .store(u64::try_from(count).unwrap_or(0), Ordering::Relaxed);
        Ok(count)
    }

    pub(crate) async fn describe(&self) -> Value {
        let counts = async {
            Ok::<_, DataError>(json!({
                "waiting": self.waiting().await?,
                "refused": self.count("refused is not null").await?,
            }))
        };
        counts
            .await
            .unwrap_or_else(|_| json!({"error": "the database did not answer"}))
    }

    /// Takes the right to send, or keeps it. One instance sends at a time, so
    /// messages stay in order.
    async fn claim(&self, clock: &Clock) -> Result<bool, DataError> {
        let claim = || async {
            let now = clock.unix_millis();
            self.0
                .database
                .statement(
                    "update scafra_outbox_sender set locked_until = ?, locked_by = ? \
                     where name = 'outbox' and (locked_until <= ? or locked_by = ?)",
                )
                .bind(now + LEASE)
                .bind(self.0.instance.as_str())
                .bind(now)
                .bind(self.0.instance.as_str())
                .execute()
                .await
        };
        if claim().await? == 1 {
            return Ok(true);
        }
        let added = self
            .0
            .database
            .insert_if_missing(
                "scafra_outbox_sender",
                "name, locked_until, locked_by",
                "'outbox', 0, ''",
            )
            .execute()
            .await?;
        Ok(added == 1 && claim().await? == 1)
    }

    async fn release(&self) -> Result<(), DataError> {
        self.0
            .database
            .statement(
                "update scafra_outbox_sender set locked_until = 0 \
                 where name = 'outbox' and locked_by = ?",
            )
            .bind(self.0.instance.as_str())
            .execute()
            .await?;
        Ok(())
    }

    async fn next(&self) -> Result<Vec<Envelope>, DataError> {
        let rows = self
            .0
            .database
            .statement(format!(
                "select id, topic, message_key, headers, body from scafra_outbox \
                 where refused is null order by position, id limit {BATCH}"
            ))
            .fetch_all()
            .await?;
        rows.iter()
            .map(|row| {
                Ok(Envelope {
                    id: row.text("id")?,
                    topic: row.text("topic")?,
                    key: row.optional_text("message_key")?,
                    headers: serde_json::from_str(&row.text("headers")?)
                        .map_err(|error| DataError::Other(error.into()))?,
                    body: row.bytes("body")?,
                })
            })
            .collect()
    }

    async fn remove(&self, sent: &[&str]) -> Result<(), DataError> {
        if sent.is_empty() {
            return Ok(());
        }
        let places = vec!["?"; sent.len()].join(", ");
        let mut statement = self
            .0
            .database
            .statement(format!("delete from scafra_outbox where id in ({places})"));
        for id in sent {
            statement = statement.bind(*id);
        }
        statement.execute().await?;
        Ok(())
    }

    async fn refuse(&self, id: &str, reason: &str) -> Result<(), DataError> {
        self.0
            .database
            .statement("update scafra_outbox set refused = ? where id = ?")
            .bind(reason)
            .bind(id)
            .execute()
            .await?;
        Ok(())
    }

    async fn forget_before(&self, time: i64) -> Result<(), DataError> {
        self.0
            .database
            .statement("delete from scafra_inbox where handled_at < ?")
            .bind(time)
            .execute()
            .await?;
        Ok(())
    }
}

#[derive(Debug, thiserror::Error)]
enum Problem {
    #[error("the outbox could not be read: {0}")]
    Database(#[from] DataError),
    #[error(transparent)]
    Broker(#[from] BrokerError),
}

impl Messages {
    /// Tries messages again that the broker refused, for example when its
    /// limits were changed.
    pub async fn retry_refused(&self) -> Result<u64, DataError> {
        let Some(store) = &self.0.store else {
            return Ok(0);
        };
        let count = store
            .0
            .database
            .statement("update scafra_outbox set refused = null where refused is not null")
            .execute()
            .await?;
        store.wake();
        Ok(count)
    }

    /// Sends what is in the outbox until the application stops.
    pub(crate) async fn empty_outbox(&self) {
        let Some(store) = &self.0.store else { return };
        let every = Duration::from_millis(self.0.settings.poll_ms.max(10));
        let mut wait = every;
        let mut cleaned: Option<std::time::Instant> = None;
        loop {
            match self.send_waiting(store).await {
                Ok(()) => wait = every,
                Err(error) => {
                    wait = (wait * 2).min(Duration::from_secs(30)).max(every);
                    tracing::warn!(%error, ?wait, "messages wait in the outbox");
                }
            }
            if cleaned.is_none_or(|at| at.elapsed() > Duration::from_secs(3_600)) {
                cleaned = Some(std::time::Instant::now());
                let kept = i64::from(self.0.settings.remember_days) * 86_400_000;
                let before = self.0.clock.unix_millis().saturating_sub(kept);
                if let Err(error) = store.forget_before(before).await {
                    tracing::warn!(%error, "old messages could not be forgotten");
                }
            }
            tokio::select! {
                // Not when the broker does not answer: a new message does not
                // change that.
                () = store.0.new.notified(), if wait == every => {}
                () = tokio::time::sleep(wait) => {}
                () = self.stopped() => break,
            }
        }
        // What the last requests saved. Another start sends the rest.
        let _ = tokio::time::timeout(Duration::from_secs(2), self.send_waiting(store)).await;
    }

    async fn send_waiting(&self, store: &Store) -> Result<(), Problem> {
        // Nobody wants to see this question once a second.
        let quiet = tracing::subscriber::NoSubscriber::default();
        while store.waiting().with_subscriber(quiet).await? > 0 {
            if !store.claim(&self.0.clock).await? {
                return Ok(());
            }
            let result = self.send_all(store).await;
            store.release().await?;
            result?;
        }
        Ok(())
    }

    async fn send_all(&self, store: &Store) -> Result<(), Problem> {
        loop {
            let batch = store.next().await?;
            if batch.is_empty() || !store.claim(&self.0.clock).await? {
                return Ok(());
            }
            let results = tokio::time::timeout(LONGEST_SEND, self.deliver(&batch))
                .await
                .map_err(|_| BrokerError::unavailable("it took too long"))?;
            let mut sent = HashSet::new();
            let mut problem = None;
            for (message, result) in batch.iter().zip(results) {
                match result {
                    Ok(()) => {
                        sent.insert(message.id.as_str());
                    }
                    Err(BrokerError::Refused(error)) => {
                        tracing::error!(
                            message = %message.id, topic = %message.topic, %error,
                            "the broker refused a message, which stays in the outbox"
                        );
                        store.refuse(&message.id, &error.to_string()).await?;
                    }
                    Err(error) => problem = Some(error),
                }
            }
            store.remove(&sent.into_iter().collect::<Vec<_>>()).await?;
            if let Some(error) = problem {
                return Err(error.into());
            }
        }
    }
}
