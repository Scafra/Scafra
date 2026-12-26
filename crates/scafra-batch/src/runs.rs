//! Runs a batch, and remembers how far it is.

use std::{
    future::Future,
    ops::{Deref, Range},
    pin::pin,
    time::{Duration, SystemTime},
};

use scafra::{
    clock::from_millis,
    data::{in_transaction, nested, unit_of_work, DefaultDriver, Driver, Fields},
    extension::Extension,
    prelude::*,
    reports::{Input, Report},
};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::{Entry, Source, SourceError};

/// The statements that make the tables, for every database.
const TABLE: &str = "create table if not exists scafra_batches (
    id varchar(64) not null primary key,
    name varchar(200) not null,
    batch_key varchar(500) not null,
    state varchar(20) not null,
    place_text text,
    done_percent bigint,
    items bigint not null,
    skipped bigint not null,
    runs bigint not null,
    last_error text,
    started_at bigint not null,
    changed_at bigint not null,
    ended_at bigint,
    locked_until bigint not null,
    locked_by varchar(64) not null
)";
const ERRORS: &str = "create table if not exists scafra_batch_errors (
    batch_id varchar(64) not null,
    place varchar(200) not null,
    error_text text not null,
    primary key (batch_id, place)
)";

/// A process that disappears loses its batches after this time.
const LEASE: Duration = Duration::from_secs(30);
const HEARTBEAT: Duration = Duration::from_secs(5);
/// Longer reasons are cut.
const LONGEST: usize = 2_000;

/// Runs batches. Inject it.
pub struct Batches<D: Driver = DefaultDriver> {
    database: Db<D>,
    clock: Clock,
}

impl<D: Driver> Clone for Batches<D> {
    fn clone(&self) -> Self {
        Self {
            database: self.database.clone(),
            clock: self.clock.clone(),
        }
    }
}

impl<D: Driver> std::fmt::Debug for Batches<D> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Batches").finish_non_exhaustive()
    }
}

/// How far a batch is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum BatchState {
    /// A process works on it, or has disappeared.
    Running,
    /// Every item was read.
    Done,
    /// It ended with an error, and goes on when it is asked for again.
    Failed,
}

impl BatchState {
    /// The word in the database.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Done => "done",
            Self::Failed => "failed",
        }
    }

    fn parse(text: &str) -> Self {
        match text {
            "done" => Self::Done,
            "failed" => Self::Failed,
            _ => Self::Running,
        }
    }
}

/// What is known about a batch.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct BatchReport {
    /// Finds the batch on the administration page.
    pub id: String,
    /// What it does.
    pub name: String,
    /// Which run it is.
    pub key: String,
    /// How far it is.
    pub state: BatchState,
    /// The same in numbers, when the source knows its end.
    pub percent: Option<u8>,
    /// The items that are done.
    pub items: u64,
    /// The items that failed.
    pub skipped: u64,
    /// How often it was begun.
    pub runs: u64,
    /// Why it ended.
    pub last_error: Option<String>,
    /// When it was begun the first time.
    pub started_at: SystemTime,
    /// When a chunk was saved the last time.
    pub changed_at: SystemTime,
    /// When it was done.
    pub ended_at: Option<SystemTime>,
}

/// An item that failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skipped {
    /// Where it is, such as `line 17`.
    pub place: String,
    /// Why it failed.
    pub error: String,
}

/// Why a batch ended before its end.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum BatchError {
    /// Another process works on it.
    #[error("the batch `{0}` runs in another process")]
    Running(String),
    /// This process lost it, because it said nothing for half a minute.
    #[error("another process has taken over the batch `{0}`")]
    Lost(String),
    /// The source cannot be read.
    #[error("the source of a batch cannot be read: {0}")]
    Source(#[source] SourceError),
    /// An item failed, and none may be skipped.
    #[error("{place}: {error}")]
    Item {
        /// Where the chunk or the item is.
        place: String,
        /// What the function answered.
        error: SourceError,
    },
    /// More items failed than may be skipped.
    #[error("more than {most} items failed; the last one is {place}: {error}")]
    Skipped {
        /// The number in [`Batch::skip`].
        most: u64,
        /// Where the last one is.
        place: String,
        /// Why it failed.
        error: String,
    },
    /// How far it is could not be saved.
    #[error(transparent)]
    Data(#[from] DataError),
}

/// Some items, in the order of the source. It can be used as a slice.
pub struct Chunk<T> {
    items: Arc<Vec<T>>,
    range: Range<usize>,
}

impl<T> Deref for Chunk<T> {
    type Target = [T];

    fn deref(&self) -> &[T] {
        &self.items[self.range.clone()]
    }
}

impl<T: std::fmt::Debug> std::fmt::Debug for Chunk<T> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_list().entries(self.iter()).finish()
    }
}

/// A batch before it runs. See [`Batches::batch`].
#[must_use = "it begins with `run`"]
pub struct Batch<'a, D: Driver = DefaultDriver> {
    batches: &'a Batches<D>,
    name: String,
    key: String,
    chunk: usize,
    skip: u64,
}

const COLUMNS: &str =
    "id, name, batch_key, state, place_text, done_percent, items, skipped, runs, \
                       last_error, started_at, changed_at, ended_at, locked_until, locked_by";

fn report<D: Driver>(row: &Fields<D>) -> Result<BatchReport, DataError> {
    let count = |name| Ok::<_, DataError>(u64::try_from(row.integer(name)?).unwrap_or(0));
    Ok(BatchReport {
        id: row.text("id")?,
        name: row.text("name")?,
        key: row.text("batch_key")?,
        state: BatchState::parse(&row.text("state")?),
        percent: row
            .optional_integer("done_percent")?
            .and_then(|percent| u8::try_from(percent).ok()),
        items: count("items")?,
        skipped: count("skipped")?,
        runs: count("runs")?,
        last_error: row.optional_text("last_error")?,
        started_at: from_millis(row.integer("started_at")?),
        changed_at: from_millis(row.integer("changed_at")?),
        ended_at: row.optional_integer("ended_at")?.map(from_millis),
    })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn id_of(name: &str, key: &str) -> String {
    let hash = Sha256::new()
        .chain_update(name)
        .chain_update([0])
        .chain_update(key);
    hex(&hash.finalize())
}

fn short(text: &str) -> String {
    text.chars().take(LONGEST).collect()
}

fn count(number: usize) -> i64 {
    i64::try_from(number).unwrap_or(i64::MAX)
}

impl<D: Driver> Batches<D> {
    /// A batch with a name, which says what it does, and a key, which says which
    /// run it is.
    pub fn batch(&self, name: impl Into<String>, key: impl ToString) -> Batch<'_, D> {
        Batch {
            batches: self,
            name: name.into(),
            key: key.to_string(),
            chunk: 500,
            skip: 0,
        }
    }

    async fn row(&self, id: &str) -> Result<Option<Fields<D>>, DataError> {
        self.database
            .statement(format!("select {COLUMNS} from scafra_batches where id = ?"))
            .bind(id)
            .independent()
            .fetch_optional()
            .await
    }

    /// How far a batch is. `None` when it was never begun.
    pub async fn find(&self, name: &str, key: &str) -> Result<Option<BatchReport>, DataError> {
        let row = self.row(&id_of(name, key)).await?;
        row.as_ref().map(report).transpose()
    }

    /// The newest batches.
    pub async fn list(&self, limit: u32) -> Result<Vec<BatchReport>, DataError> {
        let rows = self
            .database
            .statement(format!(
                "select {COLUMNS} from scafra_batches order by started_at desc, id limit {limit}"
            ))
            .fetch_all()
            .await?;
        rows.iter().map(report).collect()
    }

    /// The items of a batch that failed.
    pub async fn skipped(&self, name: &str, key: &str) -> Result<Vec<Skipped>, DataError> {
        let rows = self
            .database
            .statement(
                "select place, error_text from scafra_batch_errors where batch_id = ? order by place",
            )
            .bind(id_of(name, key))
            .fetch_all()
            .await?;
        let skipped = rows.iter().map(|row| {
            Ok(Skipped {
                place: row.text("place")?,
                error: row.text("error_text")?,
            })
        });
        skipped.collect()
    }

    /// Forgets a batch, so that the next run begins at the beginning. What it
    /// has done stays done. `false` when it runs now, or was never begun.
    pub async fn forget(&self, name: &str, key: &str) -> Result<bool, DataError> {
        self.forget_id(&id_of(name, key)).await
    }

    async fn forget_id(&self, id: &str) -> Result<bool, DataError> {
        let now = self.clock.unix_millis();
        unit_of_work(async {
            let removed = self
                .database
                .statement(
                    "delete from scafra_batches where id = ? \
                     and (state <> 'running' or locked_until <= ?)",
                )
                .bind(id)
                .bind(now)
                .execute()
                .await?;
            if removed == 1 {
                self.database
                    .statement("delete from scafra_batch_errors where batch_id = ?")
                    .bind(id)
                    .execute()
                    .await?;
            }
            Ok(removed == 1)
        })
        .await
    }

    fn report(&self) -> Report {
        let (read, forgotten) = (self.clone(), self.clone());
        let seconds = |time: SystemTime| {
            time.duration_since(SystemTime::UNIX_EPOCH)
                .map_or(0, |since| since.as_secs())
        };
        Report::new("batches", "Batches", move || {
            let batches = read.clone();
            async move {
                let Ok(all) = batches.list(100).await else {
                    return json!({"error": "the database did not answer"});
                };
                let describe = |batch: &BatchReport| {
                    json!({
                        "id": batch.id,
                        "name": batch.name,
                        "key": batch.key,
                        "state": batch.state.as_str(),
                        "percent": batch.percent,
                        "items": batch.items,
                        "skipped": batch.skipped,
                        "runs": batch.runs,
                        "lastError": batch.last_error,
                        "startedAt": seconds(batch.started_at),
                        "changedAt": seconds(batch.changed_at),
                        "endedAt": batch.ended_at.map(seconds),
                    })
                };
                all.iter().map(describe).collect()
            }
        })
        .action_with(
            "forget",
            "Allow from the beginning",
            Input::Row("id".into()),
            move |input| {
                let batches = forgotten.clone();
                async move {
                    let id = input["id"].as_str().ok_or("write {\"id\": \"...\"}")?;
                    match batches.forget_id(id).await {
                        Ok(true) => Ok(json!({"id": id})),
                        Ok(false) => Err("it runs now, or is not there".to_owned()),
                        Err(error) => Err(error.to_string()),
                    }
                }
            },
        )
    }
}

/// What this process has of a batch.
struct Own<'a, D: Driver> {
    batches: &'a Batches<D>,
    id: String,
    name: String,
    by: String,
    skip: u64,
    items: u64,
    skipped: u64,
}

impl<D: Driver> Batch<'_, D> {
    /// How many items are read and saved together. It is 500 otherwise. A larger
    /// number is faster, and more is done again after a crash.
    pub fn chunk(mut self, items: usize) -> Self {
        self.chunk = items.max(1);
        self
    }

    /// How many items may fail in all runs together. It is none otherwise.
    pub fn skip(mut self, items: u64) -> Self {
        self.skip = items;
        self
    }

    /// Reads the source to its end, and calls `work` with each chunk in a
    /// transaction. It begins after the last chunk that was saved.
    ///
    /// `work` can be called again with the items of a chunk that failed, one at
    /// a time.
    pub async fn run<S, Work, Fut, E>(
        self,
        mut source: S,
        work: Work,
    ) -> Result<BatchReport, BatchError>
    where
        S: Source,
        Work: Fn(Chunk<S::Item>) -> Fut + Send + Sync,
        Fut: Future<Output = Result<(), E>> + Send,
        E: Into<SourceError> + Send,
    {
        if in_transaction() {
            return Err(BatchError::Data(DataError::Unsupported(
                "a batch has a transaction for each chunk, so it cannot run inside another one",
            )));
        }
        let id = id_of(&self.name, &self.key);
        let by = hex(&Sha256::digest(format!(
            "{}-{:?}-{:?}",
            std::process::id(),
            std::time::Instant::now(),
            std::thread::current().id()
        )));
        let batches = self.batches;
        let place = match self.claim(&id, &by).await? {
            Ok(place) => place,
            Err(done) => return Ok(done),
        };
        let row = batches.row(&id).await?.ok_or(DataError::NotFound)?;
        let before = report(&row)?;
        let mut own = Own {
            batches,
            id,
            name: self.name,
            by,
            skip: self.skip,
            items: before.items,
            skipped: before.skipped,
        };
        tracing::info!(
            batch = own.name,
            key = self.key,
            run = before.runs,
            items = own.items,
            "a batch runs"
        );

        let (id, by) = (own.id.clone(), own.by.clone());
        let mut beat = pin!(async {
            loop {
                tokio::time::sleep(HEARTBEAT).await;
                // The lease is longer than several of these.
                if let Err(error) = batches.keep(&id, &by).await {
                    tracing::warn!(%error, "the lock of a batch could not be extended");
                }
            }
        });
        let result = {
            let all = Box::pin(own.all(&mut source, place.as_deref(), self.chunk, &work));
            tokio::select! {
                result = all => result,
                () = &mut beat => Ok(()),
            }
        };
        let (state, error) = match &result {
            Ok(()) => (BatchState::Done, None),
            Err(error) => (BatchState::Failed, Some(short(&error.to_string()))),
        };
        let ended = own.end(state, error.as_deref()).await;
        result?;
        ended?;
        let row = batches.row(&own.id).await?.ok_or(DataError::NotFound)?;
        Ok(report(&row)?)
    }

    /// Makes this process the one that works on the batch. Answers with the
    /// place where it goes on, or with the report of one that is done.
    async fn claim(
        &self,
        id: &str,
        by: &str,
    ) -> Result<Result<Option<String>, BatchReport>, BatchError> {
        let batches = self.batches;
        let now = batches.clock.unix_millis();
        batches
            .database
            .insert_if_missing(
                "scafra_batches",
                "id, name, batch_key, state, items, skipped, runs, started_at, changed_at, \
                 locked_until, locked_by",
                "?, ?, ?, 'failed', 0, 0, 0, ?, ?, 0, ''",
            )
            .bind(id)
            .bind(self.name.as_str())
            .bind(self.key.as_str())
            .bind(now)
            .bind(now)
            .independent()
            .execute()
            .await?;
        let mut seen = None;
        loop {
            let row = batches.row(id).await?.ok_or(DataError::NotFound)?;
            let before = report(&row)?;
            if before.state == BatchState::Done {
                return Ok(Err(before));
            }
            let locked = row.integer("locked_until")?;
            let now = batches.clock.unix_millis();
            if before.state != BatchState::Running || locked <= now {
                let taken = batches
                    .database
                    .statement(
                        "update scafra_batches set state = 'running', runs = runs + 1, \
                         last_error = null, locked_until = ?, locked_by = ? \
                         where id = ? and state = ? and locked_until = ?",
                    )
                    .bind(batches.lease())
                    .bind(by)
                    .bind(id)
                    .bind(before.state.as_str())
                    .bind(locked)
                    .independent()
                    .execute()
                    .await?;
                if taken == 1 {
                    return Ok(Ok(row.optional_text("place_text")?));
                }
                continue;
            }
            // The process that had it may just be gone. One that is alive makes
            // its lock longer.
            if *seen.get_or_insert(locked) != locked {
                return Err(BatchError::Running(self.name.clone()));
            }
            let left = u64::try_from(locked - now).unwrap_or(0).min(1_000);
            tokio::time::sleep(Duration::from_millis(left.max(1))).await;
        }
    }
}

impl<D: Driver> Batches<D> {
    fn lease(&self) -> i64 {
        self.clock
            .unix_millis()
            .saturating_add(count(LEASE.as_millis() as usize))
    }

    async fn keep(&self, id: &str, by: &str) -> Result<(), DataError> {
        self.database
            .statement("update scafra_batches set locked_until = ? where id = ? and locked_by = ?")
            .bind(self.lease())
            .bind(id)
            .bind(by)
            .independent()
            .execute()
            .await?;
        Ok(())
    }
}

impl<D: Driver> Own<'_, D> {
    async fn all<S, Work, Fut, E>(
        &mut self,
        source: &mut S,
        place: Option<&str>,
        most: usize,
        work: &Work,
    ) -> Result<(), BatchError>
    where
        S: Source,
        Work: Fn(Chunk<S::Item>) -> Fut + Send + Sync,
        Fut: Future<Output = Result<(), E>> + Send,
        E: Into<SourceError> + Send,
    {
        source.open(place).await.map_err(BatchError::Source)?;
        loop {
            let entries = source.read(most).await.map_err(BatchError::Source)?;
            if entries.is_empty() {
                return Ok(());
            }
            let (position, percent) = (source.position(), source.percent());
            self.chunk(entries, &position, percent, work).await?;
        }
    }

    /// Does one chunk, and saves how far the batch is in the same transaction.
    async fn chunk<T, Work, Fut, E>(
        &mut self,
        entries: Vec<Entry<T>>,
        position: &str,
        percent: Option<u8>,
        work: &Work,
    ) -> Result<(), BatchError>
    where
        T: Send + Sync,
        Work: Fn(Chunk<T>) -> Fut + Send + Sync,
        Fut: Future<Output = Result<(), E>> + Send,
        E: Into<SourceError> + Send,
    {
        let mut failed = Vec::new();
        let (mut items, mut places) = (Vec::new(), Vec::new());
        for entry in entries {
            match entry.item {
                Ok(item) => {
                    items.push(item);
                    places.push(entry.place);
                }
                Err(error) if self.skip == 0 => {
                    return Err(BatchError::Item {
                        place: entry.place,
                        error: error.into(),
                    });
                }
                Err(error) => failed.push((entry.place, error)),
            }
        }
        let items = Arc::new(items);
        let part = |range: Range<usize>| Chunk {
            items: Arc::clone(&items),
            range,
        };
        self.enough(&failed)?;
        let save = |done: usize, failed: &[(String, String)]| {
            self.save(position.to_owned(), percent, done, failed.to_vec())
        };

        let whole = unit_of_work(async {
            if !items.is_empty() {
                let done = work(part(0..items.len())).await;
                done.map_err(|error| Undo::Work(error.into()))?;
            }
            save(items.len(), &failed).await
        });
        let error = match Box::pin(whole).await {
            Ok(()) => {
                self.note(items.len(), failed.len());
                return Ok(());
            }
            Err(Undo::Batch(error)) => return Err(error),
            Err(Undo::Work(error)) => error,
        };
        if self.skip == 0 {
            let place = match places.as_slice() {
                [first, .., last] => format!("{first} to {last}"),
                [only] => only.clone(),
                [] => String::new(),
            };
            return Err(BatchError::Item { place, error });
        }

        // One at a time, so that only those that fail are left out.
        let one_by_one = unit_of_work(async {
            let mut failed = failed.clone();
            for (number, place) in places.iter().enumerate() {
                let one = nested(async {
                    let done = work(part(number..number + 1)).await;
                    done.map_err(|error| Undo::Work(error.into()))
                });
                match one.await {
                    Ok(()) => {}
                    Err(Undo::Work(error)) => {
                        failed.push((place.clone(), error.to_string()));
                        self.enough(&failed)?;
                    }
                    Err(undo) => return Err(undo),
                }
            }
            let done = items.len() + self.unread(&failed, &places) - failed.len();
            save(done, &failed).await?;
            Ok((done, failed.len()))
        });
        match Box::pin(one_by_one).await {
            Ok((done, skipped)) => {
                self.note(done, skipped);
                Ok(())
            }
            Err(Undo::Batch(error)) => Err(error),
            Err(Undo::Work(error)) => Err(BatchError::Item {
                place: String::new(),
                error,
            }),
        }
    }

    /// Those that could not be read are not among the items.
    fn unread(&self, failed: &[(String, String)], places: &[String]) -> usize {
        let is_unread = |(place, _): &&(String, String)| !places.contains(place);
        failed.iter().filter(is_unread).count()
    }

    fn note(&mut self, done: usize, skipped: usize) {
        self.items += done as u64;
        self.skipped += skipped as u64;
    }

    fn enough(&self, failed: &[(String, String)]) -> Result<(), BatchError> {
        match failed.last() {
            Some((place, error)) if self.skipped + failed.len() as u64 > self.skip => {
                Err(BatchError::Skipped {
                    most: self.skip,
                    place: place.clone(),
                    error: error.clone(),
                })
            }
            _ => Ok(()),
        }
    }

    async fn save(
        &self,
        position: String,
        percent: Option<u8>,
        done: usize,
        failed: Vec<(String, String)>,
    ) -> Result<(), Undo> {
        let database = &self.batches.database;
        for (place, error) in &failed {
            database
                .insert_if_missing(
                    "scafra_batch_errors",
                    "batch_id, place, error_text",
                    "?, ?, ?",
                )
                .bind(self.id.as_str())
                .bind(place.chars().take(200).collect::<String>())
                .bind(short(error))
                .execute()
                .await?;
        }
        let saved = database
            .statement(
                "update scafra_batches set place_text = ?, done_percent = ?, items = items + ?, \
                 skipped = skipped + ?, changed_at = ?, locked_until = ? \
                 where id = ? and locked_by = ?",
            )
            .bind(position)
            .bind(percent.map(i64::from))
            .bind(count(done))
            .bind(count(failed.len()))
            .bind(self.batches.clock.unix_millis())
            .bind(self.batches.lease())
            .bind(self.id.as_str())
            .bind(self.by.as_str())
            .execute()
            .await?;
        if saved == 1 {
            Ok(())
        } else {
            // What this chunk did is undone, and the other process does it.
            Err(Undo::Batch(BatchError::Lost(self.name.clone())))
        }
    }

    async fn end(&self, state: BatchState, error: Option<&str>) -> Result<(), DataError> {
        let now = self.batches.clock.unix_millis();
        let is_done = state == BatchState::Done;
        self.batches
            .database
            .statement(
                "update scafra_batches set state = ?, last_error = ?, ended_at = ?, \
                 done_percent = case when ? = 1 then 100 else done_percent end, \
                 locked_until = 0, locked_by = '' where id = ? and locked_by = ?",
            )
            .bind(state.as_str())
            .bind(error.map(str::to_owned))
            .bind(is_done.then_some(now))
            .bind(i64::from(is_done))
            .bind(self.id.as_str())
            .bind(self.by.as_str())
            .independent()
            .execute()
            .await?;
        Ok(())
    }
}

/// Why the transaction of a chunk is undone.
enum Undo {
    /// The function failed.
    Work(SourceError),
    Batch(BatchError),
}

impl From<DataError> for Undo {
    fn from(error: DataError) -> Self {
        Self::Batch(error.into())
    }
}

impl From<BatchError> for Undo {
    fn from(error: BatchError) -> Self {
        Self::Batch(error)
    }
}

impl<D: Driver> AsyncResource for Batches<D> {
    type ShutdownError = std::convert::Infallible;

    async fn shutdown(
        &self,
        _reason: ShutdownReason,
        _policy: ShutdownPolicy,
    ) -> Result<(), Self::ShutdownError> {
        Ok(())
    }
}

/// Makes the [`Batches`] in the main database of the application.
#[provides(default)]
pub async fn batches(
    database: Db,
    clock: Clock,
    extension: Extension,
) -> Result<Batches, DataError> {
    let ready = extension.table(&database, "scafra_batches", TABLE).await;
    ready?;
    let ready = extension
        .table(&database, "scafra_batch_errors", ERRORS)
        .await;
    ready?;
    let batches = Batches { database, clock };
    extension.report(batches.report());
    Ok(batches)
}
