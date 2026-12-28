//! Messages in the database, and the task that sends them.

use std::{
    collections::{HashMap, HashSet},
    sync::{
        atomic::{AtomicI64, AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use scafra::{data::Dialect, extension::Extension, prelude::*};
use serde_json::{json, Value};
use tokio::sync::Notify;
use tracing::instrument::WithSubscriber;

use crate::{
    messages::{lock, Messages},
    BrokerError, Envelope,
};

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
/// The most that `messaging.memory_held` may be: far below what the broker in
/// memory keeps, so it never drops one that is held.
pub(crate) const MOST_HELD: usize = crate::memory::LENGTH * 9 / 10;
/// The least that `messaging.memory_lease_ms` may be.
pub(crate) const LEAST_MEMORY_LEASE_MS: u64 = 500;

#[derive(Clone)]
pub(crate) struct Store(Arc<Shared>);

struct Shared {
    database: Db,
    /// Tells this instance from the others.
    instance: String,
    new: Notify,
    last_position: AtomicI64,
    waiting: Arc<AtomicU64>,
    /// With the broker in memory: the messages that were given to it, and the
    /// groups that have not handled each of them yet. The broker forgets them
    /// when the process stops, so the rows stay until every group is done.
    held: Mutex<HashMap<String, HashSet<String>>>,
    /// `messaging.memory_held`.
    most_held: usize,
}

impl Store {
    pub(crate) async fn open(
        database: Db,
        extension: &Extension,
        most_held: usize,
    ) -> Result<Self, DataError> {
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
            held: Mutex::default(),
            most_held,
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
    async fn claim(&self, clock: &Clock, lease: i64) -> Result<bool, DataError> {
        let claim = || async {
            let now = clock.unix_millis();
            self.0
                .database
                .statement(
                    "update scafra_outbox_sender set locked_until = ?, locked_by = ? \
                     where name = 'outbox' and (locked_until <= ? or locked_by = ?)",
                )
                .bind(now + lease)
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

    /// The oldest messages that are not held, at most `room`.
    async fn next(&self, room: usize) -> Result<Vec<Envelope>, DataError> {
        const COLUMNS: &str = "id, topic, message_key, headers, body";
        let wanted = room.min(BATCH);
        let held = self.held_ids();
        let rows = if held.is_empty() {
            self.0
                .database
                .statement(format!(
                    "select {COLUMNS} from scafra_outbox \
                     where refused is null order by position, id limit {wanted}"
                ))
                .fetch_all()
                .await?
        } else {
            // The held ones are among the first, so they are skipped by id.
            let first = self
                .0
                .database
                .statement(format!(
                    "select id from scafra_outbox where refused is null \
                     order by position, id limit {}",
                    held.len() + wanted
                ))
                .fetch_all()
                .await?;
            let mut ids = Vec::with_capacity(wanted);
            for row in &first {
                let id = row.text("id")?;
                if ids.len() < wanted && !held.contains(&id) {
                    ids.push(id);
                }
            }
            if ids.is_empty() {
                return Ok(Vec::new());
            }
            let places = vec!["?"; ids.len()].join(", ");
            let mut statement = self.0.database.statement(format!(
                "select {COLUMNS} from scafra_outbox \
                 where id in ({places}) order by position, id"
            ));
            for id in &ids {
                statement = statement.bind(id.as_str());
            }
            statement.fetch_all().await?
        };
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

    fn held_ids(&self) -> HashSet<String> {
        lock(&self.0.held).keys().cloned().collect()
    }

    fn held(&self) -> i64 {
        i64::try_from(lock(&self.0.held).len()).unwrap_or(i64::MAX)
    }

    fn is_holding(&self) -> bool {
        !lock(&self.0.held).is_empty()
    }

    /// How many more messages may be held.
    fn room(&self) -> usize {
        self.0.most_held.saturating_sub(lock(&self.0.held).len())
    }

    /// Keeps the row until each of the groups has handled the message. Is
    /// called before the broker has it, so no answer comes before.
    fn hold(&self, id: &str, groups: HashSet<String>) {
        lock(&self.0.held).insert(id.to_owned(), groups);
    }

    /// The broker in memory does not have the message.
    fn let_go(&self, id: &str) {
        lock(&self.0.held).remove(id);
    }

    /// A group has handled a message that is held, or put it aside as a dead
    /// letter. The row goes when the last one is done.
    pub(crate) async fn handled(&self, id: &str, group: &str) {
        let done = match lock(&self.0.held).get_mut(id) {
            Some(groups) => {
                groups.remove(group);
                groups.is_empty()
            }
            None => false,
        };
        if !done {
            return;
        }
        match self.remove(&[id]).await {
            Ok(()) => {
                let was_full = {
                    let mut held = lock(&self.0.held);
                    held.remove(id);
                    held.len() + 1 >= self.0.most_held
                };
                if was_full {
                    self.wake();
                }
            }
            // The next round of the sender tries again.
            Err(error) => {
                tracing::warn!(message = id, %error, "a handled message stays in the outbox")
            }
        }
    }

    /// Removes the rows of the held messages that every group has handled.
    async fn remove_handled(&self) -> Result<(), DataError> {
        let done = lock(&self.0.held)
            .iter()
            .filter(|(_, groups)| groups.is_empty())
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        for ids in done.chunks(BATCH) {
            self.remove(&ids.iter().map(String::as_str).collect::<Vec<_>>())
                .await?;
            let mut held = lock(&self.0.held);
            for id in ids {
                held.remove(id);
            }
        }
        Ok(())
    }

    /// When the application stops: what was handled goes, and another instance
    /// may send the rest at once.
    pub(crate) async fn close(&self) -> Result<(), DataError> {
        self.remove_handled().await?;
        lock(&self.0.held).clear();
        self.release().await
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
            // Held messages keep the lease, also with a long `poll_ms`.
            let pause = if store.is_holding() {
                wait.min(self.renew())
            } else {
                wait
            };
            tokio::select! {
                // Not when the broker does not answer: a new message does not
                // change that.
                () = store.0.new.notified(), if wait == every => {}
                () = tokio::time::sleep(pause) => {}
                () = self.stopped() => break,
            }
        }
        // What the last requests saved. Another start sends the rest. In
        // memory, nobody would handle them any more.
        if self.0.memory.is_none() {
            let _ = tokio::time::timeout(Duration::from_secs(2), self.send_waiting(store)).await;
        }
    }

    async fn send_waiting(&self, store: &Store) -> Result<(), Problem> {
        store.remove_handled().await?;
        // Nobody wants to see this question once a second.
        let quiet = tracing::subscriber::NoSubscriber::default();
        while store.waiting().with_subscriber(quiet).await? > store.held() {
            if !store.claim(&self.0.clock, self.lease()).await? {
                return Ok(());
            }
            let result = self.send_all(store).await;
            if !store.is_holding() {
                store.release().await?;
            }
            if !result? {
                break;
            }
        }
        // Held messages are handled in this process: another instance must not
        // send them again while it is alive.
        if store.is_holding() && !store.claim(&self.0.clock, self.lease()).await? {
            tracing::warn!(
                "another instance took over the outbox, and may send the messages that are handled here again"
            );
        }
        Ok(())
    }

    fn lease(&self) -> i64 {
        if self.0.memory.is_some() {
            i64::try_from(self.0.settings.memory_lease_ms).unwrap_or(i64::MAX)
        } else {
            LEASE
        }
    }

    /// How often an instance that holds messages keeps the lease, well within
    /// it.
    fn renew(&self) -> Duration {
        Duration::from_millis(self.0.settings.memory_lease_ms / 5)
    }

    /// The groups in this process that get messages from the topic.
    fn receivers(&self, topic: &str) -> HashSet<String> {
        if !self.0.settings.consume {
            return HashSet::new();
        }
        lock(&self.0.consumers)
            .iter()
            .filter(|consumer| consumer.is_on() && consumer.subscription.topic == topic)
            .map(|consumer| consumer.subscription.group.clone())
            .collect()
    }

    /// `true` when the broker took a message.
    async fn send_all(&self, store: &Store) -> Result<bool, Problem> {
        // The broker in memory forgets what it has when the process stops, so a
        // row stays until the message is handled. Other brokers keep what they
        // have confirmed.
        let in_memory = self.0.memory.is_some();
        let mut taken = false;
        loop {
            let room = if in_memory { store.room() } else { BATCH };
            if room == 0 {
                tracing::warn!(
                    held = store.0.most_held,
                    "messages wait in the outbox until the functions here have handled those before"
                );
                return Ok(taken);
            }
            let batch = store.next(room).await?;
            if batch.is_empty() || !store.claim(&self.0.clock, self.lease()).await? {
                return Ok(taken);
            }
            if in_memory {
                for message in &batch {
                    store.hold(&message.id, self.receivers(&message.topic));
                }
            }
            let Ok(results) = tokio::time::timeout(LONGEST_SEND, self.deliver(&batch)).await else {
                for message in batch.iter().filter(|_| in_memory) {
                    store.let_go(&message.id);
                }
                return Err(BrokerError::unavailable("it took too long").into());
            };
            let mut sent = HashSet::new();
            let mut problem = None;
            for (message, result) in batch.iter().zip(results) {
                if result.is_err() && in_memory {
                    store.let_go(&message.id);
                }
                match result {
                    Ok(()) => {
                        taken = true;
                        if !in_memory {
                            sent.insert(message.id.as_str());
                        }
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
            // Messages that nobody here receives.
            store.remove_handled().await?;
            if let Some(error) = problem {
                return Err(error.into());
            }
        }
    }
}
