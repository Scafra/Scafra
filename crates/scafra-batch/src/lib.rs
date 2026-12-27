//! Work on very many things, which goes on where it stopped.
//!
//! ```ignore
//! #[job(retries = 10)]
//! async fn import_prices(
//!     import: &ImportPrices,
//!     batches: Batches,
//!     prices: Arc<dyn Prices>,
//! ) -> Result<(), BatchError> {
//!     let done = batches
//!         .batch("import prices", &import.day)
//!         .chunk(500)
//!         .skip(100)
//!         .run(Csv::<Price>::file(&import.file), |rows| {
//!             let prices = Arc::clone(&prices);
//!             async move { prices.insert_many(&rows).await }
//!         })
//!         .await?;
//!     tracing::info!(done.items, done.skipped, "the prices are here");
//!     Ok(())
//! }
//! ```
//!
//! The rows are read and saved in chunks. What the function does with a chunk,
//! and how far the batch is, are saved **in one transaction**. So when the
//! process is killed in the middle, the next run begins with the first chunk
//! that was not saved, and no row is there twice.
//!
//! # A batch has a name and a key
//!
//! The key says which run it is, such as a day or the name of a file. One that
//! is done does nothing when it is asked for again. One that failed, or whose
//! process is gone, goes on. Two instances never work on the same one.
//!
//! # Rows that fail
//!
//! Without [`Batch::skip`], the first error ends the run. With it, a chunk that
//! fails is tried again one row at a time, and rows that still fail are written
//! to the table `scafra_batch_errors` with the reason. When there are more than
//! the number, the run ends.
//!
//! # What it reads
//!
//! | Source | |
//! |---|---|
//! | [`Csv`] | a file with columns, into a struct |
//! | [`Lines`] | a file, line by line |
//! | [`Pages`] | a query that begins after the last row |
//! | [`Items`] | a list that is in memory |
//! | your own [`Source`] | anything that can begin at a place |
//!
//! Calls to other systems in the function are not part of the transaction. They
//! can be made twice when the process stops at the wrong time.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod runs;
mod source;

pub use runs::{Batch, BatchError, BatchReport, BatchState, Batches, Chunk, Skipped};
#[cfg(feature = "csv")]
pub use source::Csv;
pub use source::{Entry, Items, Lines, Pages, Source, SourceError};

scafra::module!();
