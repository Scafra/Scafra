//! Texts that are found by what they mean.

use std::{cmp::Ordering, collections::BinaryHeap, fmt::Write as _};

use scafra::{
    data::{unit_of_work, DefaultDriver, Dialect, Tenant, Vector},
    extension::Extension,
    prelude::*,
};
use serde::Serialize;
use sha2::{Digest as _, Sha256};

use crate::{Ai, AiError};

/// The rows that are read at once when the application compares them itself.
const PAGE: i64 = 500;
/// The most dimensions that an index of pgvector can have.
const INDEXED: u32 = 2_000;

/// Keeps texts and finds them by their meaning.
///
/// ```ignore
/// documents.put("handbook", "holidays", &text).await?;
/// let found = documents.search("handbook", "How many days off do I have?", 5).await?;
/// ```
///
/// - A long text is cut into parts at the end of a paragraph or a sentence. A
///   search finds parts, the best first.
/// - `put` with the same text does nothing, so everything can be put again
///   after each change. It is part of the transaction that is running.
/// - Customers never find the documents of each other. A document without a
///   customer is found only without one.
/// - A search answers with texts, and knows nothing of who may read them. Use a
///   collection for each group of readers.
///
/// Without `ai.documents.pgvector` the application compares every part of the
/// collection, which is exact and works in every database. That takes longer
/// the more there are; `docs/guide.md` has measurements.
#[derive(Clone)]
pub struct Documents(Arc<State>);

struct State {
    ai: Ai,
    database: Db,
    clock: Clock,
    pgvector: bool,
    part_size: usize,
}

impl std::fmt::Debug for Documents {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Documents").finish_non_exhaustive()
    }
}

/// A part of a document that fits a question.
#[derive(Debug, Clone, PartialEq, Serialize, Schema)]
pub struct Found {
    /// What the document was called in `put`.
    pub id: String,
    /// The number of the part, from 0.
    pub part: i64,
    /// Its text.
    pub text: String,
    /// How much it means the same, where 1 is the most.
    pub score: f64,
}

impl AsyncResource for Documents {
    type ShutdownError = std::convert::Infallible;

    async fn shutdown(
        &self,
        _reason: ShutdownReason,
        _policy: ShutdownPolicy,
    ) -> Result<(), Self::ShutdownError> {
        Ok(())
    }
}

/// Used unless the application provides its own.
#[provides(default)]
pub async fn documents(
    ai: Ai,
    database: Db,
    clock: Clock,
    extension: Extension,
) -> Result<Documents, AiError> {
    let settings = ai.settings();
    let (pgvector, dimensions) = (
        settings.documents.pgvector,
        settings.embeddings.dimensions.filter(|number| *number > 0),
    );
    let part_size = settings.documents.part_size.max(100);
    let table = match (database.dialect(), pgvector, dimensions) {
        (Dialect::Postgres, true, Some(dimensions)) => {
            let mut table = table(&format!("vector({dimensions})"));
            if dimensions <= INDEXED {
                table.push_str(
                    ";create index if not exists scafra_documents_place on scafra_documents \
                     using hnsw (place vector_cosine_ops)",
                );
            }
            table
        }
        (Dialect::Postgres, true, None) => {
            return Err(AiError::Setup(
                "`ai.documents.pgvector` needs `ai.embeddings.dimensions`".to_owned(),
            ))
        }
        (_, true, _) => {
            return Err(AiError::Setup(
                "`ai.documents.pgvector` needs PostgreSQL".to_owned(),
            ))
        }
        (Dialect::Postgres, false, _) => table("bytea"),
        (_, false, _) => table("blob"),
    };
    if pgvector {
        // Only the owner of the database may be able to do this, so it is not
        // an error when it is there already.
        let extension = database.statement("create extension if not exists vector");
        if let Err(error) = extension.independent().execute().await {
            tracing::warn!(%error, "the extension `vector` of PostgreSQL was not made; run `create extension vector` as the owner of the database");
        }
    }
    extension
        .table(&database, "scafra_documents", &table)
        .await?;
    Ok(Documents(Arc::new(State {
        ai,
        database,
        clock,
        pgvector,
        part_size,
    })))
}

fn table(vector: &str) -> String {
    format!(
        "create table if not exists scafra_documents (
    tenant varchar(63) not null,
    collection varchar(150) not null,
    id varchar(200) not null,
    part bigint not null,
    body text not null,
    place {vector} not null,
    model varchar(200) not null,
    sum varchar(64) not null,
    changed_at bigint not null,
    primary key (tenant, collection, id, part)
)"
    )
}

fn tenant() -> String {
    Tenant::current().map_or_else(String::new, |tenant| tenant.name().to_owned())
}

/// A name that is too long would be cut by some databases, and then be another.
fn check(collection: &str, id: &str) -> Result<(), AiError> {
    if collection.is_empty() || collection.chars().count() > 150 {
        return Err(AiError::Setup(
            "the name of a collection has 1 to 150 characters".to_owned(),
        ));
    }
    if id.is_empty() || id.chars().count() > 200 {
        return Err(AiError::Setup(
            "the name of a document has 1 to 200 characters".to_owned(),
        ));
    }
    Ok(())
}

impl Documents {
    /// Keeps a text, in place of the one with this name. Answers with `false`
    /// when it is the same as before.
    pub async fn put(&self, collection: &str, id: &str, text: &str) -> Result<bool, AiError> {
        check(collection, id)?;
        let state = &*self.0;
        let model = state.ai.embedder()?.model().to_owned();
        let mut hash = Sha256::new();
        hash.update(state.part_size.to_le_bytes());
        hash.update(text);
        let sum = hash.finalize().iter().fold(String::new(), |mut sum, byte| {
            let _ = write!(sum, "{byte:02x}");
            sum
        });
        let tenant = tenant();
        let known = state
            .database
            .statement(
                "select part from scafra_documents where tenant = ? and collection = ? \
                 and id = ? and part = 0 and sum = ? and model = ?",
            )
            .bind(tenant.as_str())
            .bind(collection)
            .bind(id)
            .bind(sum.as_str())
            .bind(model.as_str());
        if known.fetch_optional().await?.is_some() {
            return Ok(false);
        }
        let parts = split(text, state.part_size);
        // Before the transaction, because it takes long.
        let places = state.ai.embed(parts.iter().cloned()).await?;
        let now = state.clock.unix_millis();
        let insert = if state.pgvector {
            "insert into scafra_documents (tenant, collection, id, part, body, place, model, sum, \
             changed_at) values (?, ?, ?, ?, ?, cast(? as vector), ?, ?, ?)"
        } else {
            "insert into scafra_documents (tenant, collection, id, part, body, place, model, sum, \
             changed_at) values (?, ?, ?, ?, ?, ?, ?, ?, ?)"
        };
        let work = async {
            self.delete(&tenant, collection, id).await?;
            for ((number, part), place) in (0_i64..).zip(&parts).zip(places) {
                let place = Vector::from(place);
                let row = state
                    .database
                    .statement(insert)
                    .bind(tenant.as_str())
                    .bind(collection)
                    .bind(id)
                    .bind(number)
                    .bind(part.as_str());
                let row = if state.pgvector {
                    row.bind(place.to_string())
                } else {
                    row.bind(place.to_bytes())
                };
                row.bind(model.as_str())
                    .bind(sum.as_str())
                    .bind(now)
                    .execute()
                    .await?;
            }
            Ok::<_, AiError>(())
        };
        unit_of_work(Box::pin(work)).await?;
        Ok(true)
    }

    /// Forgets a document. Answers with `false` when there is none.
    pub async fn remove(&self, collection: &str, id: &str) -> Result<bool, AiError> {
        Ok(self.delete(&tenant(), collection, id).await? > 0)
    }

    async fn delete(&self, tenant: &str, collection: &str, id: &str) -> Result<u64, AiError> {
        let delete = "delete from scafra_documents where tenant = ? and collection = ? and id = ?";
        let statement = self.0.database.statement(delete);
        let statement = statement.bind(tenant).bind(collection).bind(id);
        Ok(statement.execute().await?)
    }

    /// The parts of the collection that fit the question most, at most `count`.
    pub async fn search(
        &self,
        collection: &str,
        question: &str,
        count: usize,
    ) -> Result<Vec<Found>, AiError> {
        if count == 0 {
            return Ok(Vec::new());
        }
        let state = &*self.0;
        let model = state.ai.embedder()?.model().to_owned();
        let place = Vector::from(state.ai.embed_one(question).await?);
        if state.pgvector {
            self.nearest(collection, &model, &place, count).await
        } else {
            self.compared(collection, &model, &place, count).await
        }
    }

    /// PostgreSQL finds them.
    async fn nearest(
        &self,
        collection: &str,
        model: &str,
        place: &Vector,
        count: usize,
    ) -> Result<Vec<Found>, AiError> {
        // An index looks at the nearest rows of everybody, and the condition
        // comes after. So it goes on until there are enough.
        let work = async {
            let database = &self.0.database;
            let more = "set local hnsw.iterative_scan = strict_order";
            if let Err(error) = nested_statement(database, more).await {
                tracing::debug!(%error, "pgvector is older than 0.8, and may find fewer");
            }
            let rows = database
                .statement(
                    "select id, part, body, cast(1 - (place <=> cast(? as vector)) as text) as score \
                     from scafra_documents where tenant = ? and collection = ? and model = ? \
                     order by place <=> cast(? as vector) limit ?",
                )
                .bind(place.to_string())
                .bind(tenant())
                .bind(collection)
                .bind(model)
                .bind(place.to_string())
                .bind(i64::try_from(count).unwrap_or(i64::MAX))
                .fetch_all()
                .await?;
            Ok::<_, AiError>(rows)
        };
        let rows = unit_of_work(Box::pin(work)).await?;
        let found = rows.iter().map(|row| {
            Ok(Found {
                id: row.text("id")?,
                part: row.integer("part")?,
                text: row.text("body")?,
                score: row.text("score")?.parse().unwrap_or(0.0),
            })
        });
        found.collect()
    }

    /// The application compares each of them.
    async fn compared(
        &self,
        collection: &str,
        model: &str,
        place: &Vector,
        count: usize,
    ) -> Result<Vec<Found>, AiError> {
        let tenant = tenant();
        let mut best = BinaryHeap::<Candidate>::new();
        let mut last = (String::new(), -1);
        loop {
            let rows = self
                .0
                .database
                .statement(
                    "select id, part, place from scafra_documents \
                     where tenant = ? and collection = ? and model = ? \
                     and (id > ? or (id = ? and part > ?)) order by id, part limit ?",
                )
                .bind(tenant.as_str())
                .bind(collection)
                .bind(model)
                .bind(last.0.as_str())
                .bind(last.0.as_str())
                .bind(last.1)
                .bind(PAGE)
                .fetch_all()
                .await?;
            let is_last = (rows.len() as i64) < PAGE;
            for row in rows {
                last = (row.text("id")?, row.integer("part")?);
                let own = Vector::from_bytes(&row.bytes("place")?);
                let Some(score) = own.and_then(|own| own.similarity(place)) else {
                    continue;
                };
                best.push(Candidate {
                    score,
                    id: last.0.clone(),
                    part: last.1,
                });
                if best.len() > count {
                    best.pop();
                }
            }
            if is_last {
                break;
            }
        }
        let mut found = Vec::with_capacity(best.len());
        // The best is the smallest here.
        for one in best.into_sorted_vec() {
            let row = self
                .0
                .database
                .statement(
                    "select body from scafra_documents where tenant = ? and collection = ? \
                     and id = ? and part = ?",
                )
                .bind(tenant.as_str())
                .bind(collection)
                .bind(one.id.as_str())
                .bind(one.part)
                .fetch_optional()
                .await?;
            // Somebody can have removed it since.
            if let Some(row) = row {
                found.push(Found {
                    text: row.text("body")?,
                    id: one.id,
                    part: one.part,
                    score: one.score,
                });
            }
        }
        Ok(found)
    }
}

/// A failure of the statement leaves the transaction as it was.
async fn nested_statement(database: &Db<DefaultDriver>, sql: &str) -> Result<(), AiError> {
    let work = async {
        database.statement(sql).execute().await?;
        Ok::<_, AiError>(())
    };
    scafra::data::nested(Box::pin(work)).await
}

/// The worst is the largest, so that the heap gives it away first.
#[derive(Debug, PartialEq)]
struct Candidate {
    score: f64,
    id: String,
    part: i64,
}

impl Eq for Candidate {}

impl Ord for Candidate {
    fn cmp(&self, other: &Self) -> Ordering {
        let by_name = || (&self.id, self.part).cmp(&(&other.id, other.part));
        other.score.total_cmp(&self.score).then_with(by_name)
    }
}

impl PartialOrd for Candidate {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Cuts a text at the best place before each part is too long. An empty text is
/// one empty part.
fn split(text: &str, size: usize) -> Vec<String> {
    let mut parts = Vec::new();
    let mut rest = text.trim();
    while let Some((end, _)) = rest.char_indices().nth(size) {
        let (head, _) = rest.split_at(end);
        // Not so early that a part has nothing to say.
        let after = |mark: &str| {
            let place = head.rfind(mark)? + mark.len();
            (place > end / 3).then_some(place)
        };
        let marks = ["\n\n", "\n", ". ", "? ", "! ", " "];
        let cut = marks.into_iter().find_map(after).unwrap_or(end);
        let (part, more) = rest.split_at(cut);
        parts.push(part.trim().to_owned());
        rest = more.trim_start();
    }
    if !rest.is_empty() || parts.is_empty() {
        parts.push(rest.to_owned());
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_is_cut_where_something_ends() {
        let text = "One two three.\n\nFour five six. Seven eight nine ten eleven";
        assert_eq!(
            split(text, 24),
            [
                "One two three.",
                "Four five six.",
                "Seven eight nine ten",
                "eleven"
            ]
        );
        assert_eq!(split("æøåæøåæøå", 4), ["æøåæ", "øåæø", "å"]);
        assert_eq!(split("  ", 4), [""]);
    }
}
