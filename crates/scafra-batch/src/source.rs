//! Where the items of a batch come from.

use std::{future::Future, marker::PhantomData, path::PathBuf, pin::Pin};

use serde::{de::DeserializeOwned, Serialize};
use tokio::{
    fs::File,
    io::{AsyncBufReadExt, AsyncSeekExt, BufReader},
};

/// Why a source cannot be read.
pub type SourceError = Box<dyn std::error::Error + Send + Sync>;

/// One item, or why it could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry<T> {
    /// Where it is, for people: `line 17`.
    pub place: String,
    /// The item. An error counts as an item that failed.
    pub item: Result<T, String>,
}

/// Something that can be read from a place on.
pub trait Source: Send {
    /// What it has.
    type Item: Send + Sync;

    /// Goes to a place that [`Source::position`] gave in an earlier run, or to
    /// the beginning. It is called once, before anything else.
    fn open(
        &mut self,
        position: Option<&str>,
    ) -> impl Future<Output = Result<(), SourceError>> + Send;

    /// The next items, at most this many. None at all is the end.
    fn read(
        &mut self,
        most: usize,
    ) -> impl Future<Output = Result<Vec<Entry<Self::Item>>, SourceError>> + Send;

    /// The place after the last item that was read.
    fn position(&self) -> String;

    /// How much was read, from 0 to 100, when that is known.
    fn percent(&self) -> Option<u8> {
        None
    }
}

fn part(done: u64, all: u64) -> Option<u8> {
    let percent = done.saturating_mul(100).checked_div(all)?;
    u8::try_from(percent.min(100)).ok()
}

/// The place in a file, with its size, which shows that it is another file.
fn numbers<const N: usize>(position: &str) -> Result<[u64; N], SourceError> {
    let numbers = position.split(':').map(str::parse::<u64>);
    let numbers = numbers.collect::<Result<Vec<_>, _>>()?;
    numbers
        .try_into()
        .map_err(|_| format!("the place `{position}` is that of another source").into())
}

fn same_size(path: &std::path::Path, before: u64, now: u64) -> Result<(), SourceError> {
    if before == now {
        return Ok(());
    }
    Err(format!(
        "the file {} had {before} bytes when the batch began, and has {now} now; use another key for another file",
        path.display()
    )
    .into())
}

/// The lines of a text file.
#[derive(Debug)]
pub struct Lines {
    path: PathBuf,
    reader: Option<BufReader<File>>,
    size: u64,
    offset: u64,
    line: u64,
}

impl Lines {
    /// The file with this path. It must stay as it is until the batch is done.
    pub fn file(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            reader: None,
            size: 0,
            offset: 0,
            line: 0,
        }
    }
}

impl Source for Lines {
    type Item = String;

    async fn open(&mut self, position: Option<&str>) -> Result<(), SourceError> {
        let failed = |error| format!("{} cannot be read: {error}", self.path.display());
        let mut file = File::open(&self.path).await.map_err(failed)?;
        self.size = file.metadata().await?.len();
        if let Some(position) = position {
            let [size, offset, line] = numbers(position)?;
            same_size(&self.path, size, self.size)?;
            file.seek(std::io::SeekFrom::Start(offset)).await?;
            (self.offset, self.line) = (offset, line);
        }
        self.reader = Some(BufReader::new(file));
        Ok(())
    }

    async fn read(&mut self, most: usize) -> Result<Vec<Entry<String>>, SourceError> {
        let reader = self.reader.as_mut().ok_or("the source is not open")?;
        let mut entries = Vec::new();
        let mut bytes = Vec::new();
        while entries.len() < most {
            bytes.clear();
            let read = reader.read_until(b'\n', &mut bytes).await?;
            if read == 0 {
                break;
            }
            self.offset += read as u64;
            self.line += 1;
            if bytes.ends_with(b"\n") {
                bytes.pop();
            }
            if bytes.ends_with(b"\r") {
                bytes.pop();
            }
            entries.push(Entry {
                place: format!("line {}", self.line),
                item: std::str::from_utf8(&bytes)
                    .map(str::to_owned)
                    .map_err(|error| error.to_string()),
            });
        }
        Ok(entries)
    }

    fn position(&self) -> String {
        format!("{}:{}:{}", self.size, self.offset, self.line)
    }

    fn percent(&self) -> Option<u8> {
        part(self.offset, self.size)
    }
}

/// The rows of a file with a value for each column, read into a type. The first
/// line has the names of the columns.
#[cfg(feature = "csv")]
#[derive(Debug)]
pub struct Csv<T> {
    path: PathBuf,
    delimiter: u8,
    reader: Option<Box<(csv::Reader<std::fs::File>, csv::StringRecord)>>,
    size: u64,
    /// The byte, the line and the number of the record.
    place: [u64; 3],
    item: PhantomData<fn() -> T>,
}

#[cfg(feature = "csv")]
impl<T> Csv<T> {
    /// The file with this path. It must stay as it is until the batch is done.
    pub fn file(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            delimiter: b',',
            reader: None,
            size: 0,
            place: [0, 0, 0],
            item: PhantomData,
        }
    }

    /// Between the values, such as `;` in many countries. Otherwise it is `,`.
    pub fn delimiter(mut self, delimiter: u8) -> Self {
        self.delimiter = delimiter;
        self
    }
}

#[cfg(feature = "csv")]
fn at(place: [u64; 3]) -> csv::Position {
    let mut position = csv::Position::new();
    position.set_byte(place[0]);
    position.set_line(place[1]);
    position.set_record(place[2]);
    position
}

#[cfg(feature = "csv")]
impl<T: DeserializeOwned + Send + Sync + 'static> Source for Csv<T> {
    type Item = T;

    async fn open(&mut self, position: Option<&str>) -> Result<(), SourceError> {
        let (path, delimiter) = (self.path.clone(), self.delimiter);
        let position = position.map(numbers::<4>).transpose()?;
        let opened = tokio::task::spawn_blocking(move || {
            let failed = |error| format!("{} cannot be read: {error}", path.display());
            let file = std::fs::File::open(&path).map_err(failed)?;
            let size = file.metadata()?.len();
            let mut reader = csv::ReaderBuilder::new()
                .delimiter(delimiter)
                .from_reader(file);
            let headers = reader.headers()?.clone();
            if let Some([before, byte, line, record]) = position {
                same_size(&path, before, size)?;
                reader.seek(at([byte, line, record]))?;
            }
            let place = reader.position();
            let place = [place.byte(), place.line(), place.record()];
            Ok::<_, SourceError>((Box::new((reader, headers)), size, place))
        });
        let (reader, size, place) = opened.await??;
        (self.reader, self.size, self.place) = (Some(reader), size, place);
        Ok(())
    }

    async fn read(&mut self, most: usize) -> Result<Vec<Entry<T>>, SourceError> {
        let mut open = self.reader.take().ok_or("the source is not open")?;
        let read = tokio::task::spawn_blocking(move || {
            let (reader, headers) = &mut *open;
            let mut entries = Vec::new();
            let mut record = csv::StringRecord::new();
            while entries.len() < most {
                let line = reader.position().line();
                let item = match reader.read_record(&mut record) {
                    Ok(false) => break,
                    Ok(true) => record.deserialize::<T>(Some(headers)),
                    Err(error) if error.is_io_error() => return Err(error.into()),
                    Err(error) => Err(error),
                };
                entries.push(Entry {
                    place: format!(
                        "line {}",
                        record.position().map_or(line, csv::Position::line)
                    ),
                    item: item.map_err(|error| error.to_string()),
                });
            }
            Ok::<_, SourceError>((open, entries))
        });
        let (open, entries) = read.await??;
        let place = open.0.position();
        self.place = [place.byte(), place.line(), place.record()];
        self.reader = Some(open);
        Ok(entries)
    }

    fn position(&self) -> String {
        let [byte, line, record] = self.place;
        format!("{}:{byte}:{line}:{record}", self.size)
    }

    fn percent(&self) -> Option<u8> {
        part(self.place[0], self.size)
    }
}

/// The rows of a query that begins after the last row that was read. It needs
/// an order that never changes, such as that of the primary key.
///
/// ```ignore
/// Pages::by(|order: &Order| order.id, |after, most| {
///     let orders = Arc::clone(&orders);
///     async move { orders.after(after.unwrap_or(0), most).await }
/// })
/// ```
pub struct Pages<T, K> {
    key: Box<dyn Fn(&T) -> K + Send + Sync>,
    query: Box<Query<T, K>>,
    after: Option<K>,
}

type Answer<T> = Pin<Box<dyn Future<Output = Result<Vec<T>, SourceError>> + Send>>;
type Query<T, K> = dyn Fn(Option<K>, usize) -> Answer<T> + Send + Sync;

impl<T, K> std::fmt::Debug for Pages<T, K> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Pages").finish_non_exhaustive()
    }
}

impl<T: 'static, K: 'static> Pages<T, K> {
    /// `key` is what the rows are ordered by. `query` gets that of the last row,
    /// and the number of rows to read.
    pub fn by<Fut, E>(
        key: impl Fn(&T) -> K + Send + Sync + 'static,
        query: impl Fn(Option<K>, usize) -> Fut + Send + Sync + 'static,
    ) -> Self
    where
        Fut: Future<Output = Result<Vec<T>, E>> + Send + 'static,
        E: Into<SourceError>,
    {
        Self {
            key: Box::new(key),
            query: Box::new(move |after, most| {
                let answer = query(after, most);
                Box::pin(async move { answer.await.map_err(Into::into) })
            }),
            after: None,
        }
    }
}

impl<T, K> Source for Pages<T, K>
where
    T: Send + Sync,
    K: Serialize + DeserializeOwned + Clone + Send + Sync,
{
    type Item = T;

    async fn open(&mut self, position: Option<&str>) -> Result<(), SourceError> {
        self.after = position.map(serde_json::from_str).transpose()?;
        Ok(())
    }

    async fn read(&mut self, most: usize) -> Result<Vec<Entry<T>>, SourceError> {
        let rows = (self.query)(self.after.clone(), most).await?;
        if let Some(last) = rows.last() {
            self.after = Some((self.key)(last));
        }
        let entry = |row: T| Entry {
            place: serde_json::to_string(&(self.key)(&row)).unwrap_or_default(),
            item: Ok(row),
        };
        Ok(rows.into_iter().map(entry).collect())
    }

    fn position(&self) -> String {
        serde_json::to_string(&self.after).unwrap_or_default()
    }
}

/// A list that is in memory. It must be the same in each run.
#[derive(Debug)]
pub struct Items<T> {
    items: std::vec::IntoIter<T>,
    all: usize,
}

impl<T> Items<T> {
    /// These items, in this order.
    pub fn new(items: impl IntoIterator<Item = T>) -> Self {
        let items = items.into_iter().collect::<Vec<_>>();
        Self {
            all: items.len(),
            items: items.into_iter(),
        }
    }

    fn done(&self) -> usize {
        self.all - self.items.len()
    }
}

impl<T: Send + Sync> Source for Items<T> {
    type Item = T;

    async fn open(&mut self, position: Option<&str>) -> Result<(), SourceError> {
        if let Some(position) = position {
            let done = position.parse::<usize>()?;
            if let Some(last) = done.checked_sub(1) {
                self.items.nth(last);
            }
        }
        Ok(())
    }

    async fn read(&mut self, most: usize) -> Result<Vec<Entry<T>>, SourceError> {
        let first = self.done() + 1;
        let items = self.items.by_ref().take(most).enumerate();
        let entries = items.map(|(place, item)| Entry {
            place: format!("item {}", first + place),
            item: Ok(item),
        });
        Ok(entries.collect())
    }

    fn position(&self) -> String {
        self.done().to_string()
    }

    fn percent(&self) -> Option<u8> {
        part(self.done() as u64, self.all as u64)
    }
}
