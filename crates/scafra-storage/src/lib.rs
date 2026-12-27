#![forbid(unsafe_code)]
#![warn(missing_docs)]
//! Files on disk, in S3, Azure and Google Cloud, with one API.
//!
//! ```ignore
//! #[post("/pictures")]
//! #[limits(body = "20MB")]
//! async fn receive(storage: Storage, user: CurrentUser, upload: Upload) -> Result<Json<StoredFile>> {
//!     let path = format!("pictures/{}.jpg", Uuid::new_v4());
//!     Ok(Json(storage.receive(&path, upload).await?))
//! }
//!
//! #[get("/pictures/{id}")]
//! async fn show(storage: Storage, Path(id): Path<Uuid>) -> Result<Download> {
//!     Ok(storage.download(&format!("pictures/{id}.jpg")).await?)
//! }
//! ```
//!
//! ```yaml
//! storage:
//!   url: s3://my-bucket/uploads   # file:/var/lib/shop, az://container, gs://bucket
//!   region: eu-north-1
//!   disks:
//!     invoices: { url: "file:/var/lib/shop/invoices" }
//! ```
//!
//! | `url` | Feature | Keys |
//! |---|---|---|
//! | `file:<directory>` | | |
//! | `memory:` | | |
//! | `s3://<bucket>/<prefix>` | `s3` | `access_key` and `secret_key`, or those of the machine |
//! | `az://<container>/<prefix>` | `azure` | `access_key` is the account and `secret_key` its key, or those of the machine |
//! | `gs://<bucket>/<prefix>` | `gcs` | `secret_key` is the key of a service account as JSON, or those of the machine |
//!
//! Without a `url`, files are in `.scafra/storage` in development, and
//! production does not start. Each test has an empty storage in memory.
//!
//! A file appears when it is complete. Files that go through the application
//! are never kept in memory as a whole.

pub mod links;
mod open;
pub mod settings;

use std::{sync::Arc, time::Duration};

use bytes::Bytes;
use futures_util::TryStreamExt;
use object_store::{
    buffered::BufWriter, path::Path, Attribute, Attributes, ObjectMeta, ObjectStore, ObjectStoreExt,
};
use scafra::{extension::Extension, prelude::*, web::Pieces};
use serde::{Deserialize, Serialize};

pub use object_store;
pub use settings::{DiskSettings, StorageSettings};

/// How much of a file is in memory while it is received. Not less than what
/// S3 asks of a part.
const PIECE: usize = 5 * 1024 * 1024;

/// Why a file could not be read or written.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum StorageError {
    /// There is no such file.
    #[error("there is no such file")]
    NotFound,
    /// Such as one with `..` in it.
    #[error("`{0}` cannot be the path of a file")]
    Path(String),
    /// There is a file with this name already.
    #[error("there is already a file at `{0}`")]
    AlreadyExists(String),
    /// The upload broke off or is too large.
    #[error("the file did not arrive: {0}")]
    Upload(#[from] scafra::web::UploadError),
    /// There is no disk with this name in the configuration.
    #[error("`storage.disks.{0}` is not in the configuration")]
    NoDisk(String),
    /// The configuration of a disk is not valid.
    #[error("{0}")]
    Settings(String),
    /// The store does not work.
    #[error("the storage does not work: {0}")]
    Failed(#[source] object_store::Error),
}

impl From<object_store::Error> for StorageError {
    fn from(error: object_store::Error) -> Self {
        match error {
            object_store::Error::NotFound { .. } => Self::NotFound,
            object_store::Error::AlreadyExists { path, .. } => Self::AlreadyExists(path),
            object_store::Error::InvalidPath { source } => Self::Path(source.to_string()),
            error => Self::Failed(error),
        }
    }
}

impl From<StorageError> for AppError {
    fn from(error: StorageError) -> Self {
        match error {
            // The path can come from the address, where such a file is not.
            StorageError::NotFound | StorageError::Path(_) => Self::NotFound,
            StorageError::AlreadyExists(_) => Self::Problem(
                Problem::new(409, "file_exists").detail("There is already a file with that name."),
            ),
            StorageError::Upload(error) => error.into(),
            error => Self::internal(error),
        }
    }
}

/// What the storage knows about a file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub struct StoredFile {
    /// Where it is.
    pub path: String,
    /// How large it is.
    pub bytes: u64,
    /// Milliseconds since 1970.
    pub changed: i64,
}

type Signed = futures_util::future::BoxFuture<'static, Result<String, object_store::Error>>;

/// Makes an address of the service where a file can be read for a time.
pub(crate) type Sign = Arc<dyn Fn(Path, Duration) -> Signed + Send + Sync>;

/// One place with files. Clones share it.
#[derive(Clone)]
pub struct Storage {
    disk: Arc<Disk>,
    disks: Arc<std::collections::BTreeMap<String, Storage>>,
}

pub(crate) struct Disk {
    name: String,
    store: Arc<dyn ObjectStore>,
    signer: Option<Sign>,
    /// Put before every path.
    prefix: Path,
    /// The store keeps the type of a file.
    keeps_types: bool,
    links: links::Links,
}

impl std::fmt::Debug for Storage {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Storage")
            .field("name", &self.disk.name)
            .field("store", &self.disk.store.to_string())
            .field("disks", &self.disks.keys())
            .finish_non_exhaustive()
    }
}

impl Storage {
    /// Another place, from `storage.disks`.
    pub fn disk(&self, name: &str) -> Result<Self, StorageError> {
        let found = self.disks.get(name).cloned();
        found.ok_or_else(|| StorageError::NoDisk(name.to_owned()))
    }

    /// Stores a small file, and replaces the one that was there.
    pub async fn put(
        &self,
        path: &str,
        content: impl Into<Bytes>,
    ) -> Result<StoredFile, StorageError> {
        let content = content.into();
        let bytes = content.len() as u64;
        let mut writer = self.writer(path)?;
        writer.write(content).await?;
        let file = writer.finish().await?;
        debug_assert_eq!(file.bytes, bytes);
        Ok(file)
    }

    /// Stores what a client sends, piece by piece: an `Upload`, or a part of a
    /// `Multipart`. Nothing is stored when the client goes away.
    ///
    /// Never use a name from the client as the path.
    pub async fn receive(
        &self,
        path: &str,
        mut upload: impl Pieces,
    ) -> Result<StoredFile, StorageError> {
        let mut writer = self.writer(path)?;
        while let Some(piece) = upload.piece().await? {
            writer.write(piece).await?;
        }
        writer.finish().await
    }

    /// Stores a file that the application makes piece by piece.
    pub fn writer(&self, path: &str) -> Result<StorageWriter, StorageError> {
        let full = self.full(path)?;
        let mut target = BufWriter::with_capacity(Arc::clone(&self.disk.store), full, PIECE);
        if self.disk.keeps_types {
            let kind = scafra::web::content_type(path);
            let kind = Attributes::from_iter([(Attribute::ContentType, kind)]);
            target = target.with_attributes(kind);
        }
        Ok(StorageWriter {
            storage: self.clone(),
            path: path.to_owned(),
            target: Some(target),
            bytes: 0,
        })
    }

    /// The whole file in memory. See [`Storage::download`] for large ones.
    pub async fn read(&self, path: &str) -> Result<Bytes, StorageError> {
        let file = self.disk.store.get(&self.full(path)?).await?;
        Ok(file.bytes().await?)
    }

    /// Sends the file to the client, piece by piece.
    ///
    /// The type is that of the end of the name. A page or a script is sent as
    /// something to save, because it would otherwise run as a part of the
    /// application, and it can come from anyone.
    pub async fn download(&self, path: &str) -> Result<Download, StorageError> {
        let file = self.disk.store.get(&self.full(path)?).await?;
        let bytes = file.meta.size;
        let pieces = file.into_stream().map_err(std::io::Error::other);
        let download = Download::reader(tokio_util::io::StreamReader::new(pieces)).length(bytes);
        let kind = scafra::web::content_type(path);
        let is_active = ["html", "svg", "xml", "javascript", "wasm"]
            .iter()
            .any(|active| kind.contains(active));
        Ok(if is_active {
            download.name(path.rsplit('/').next().unwrap_or(path))
        } else {
            download.content_type(kind)
        })
    }

    /// `None` when there is no such file.
    pub async fn info(&self, path: &str) -> Result<Option<StoredFile>, StorageError> {
        match self.disk.store.head(&self.full(path)?).await {
            Ok(found) => Ok(Some(self.described(found))),
            Err(object_store::Error::NotFound { .. }) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    /// Whether there is a file.
    pub async fn exists(&self, path: &str) -> Result<bool, StorageError> {
        Ok(self.info(path).await?.is_some())
    }

    /// It is no error when the file is not there.
    pub async fn delete(&self, path: &str) -> Result<(), StorageError> {
        match self.disk.store.delete(&self.full(path)?).await {
            Ok(()) | Err(object_store::Error::NotFound { .. }) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    /// Copies a file inside the store.
    pub async fn copy(&self, from: &str, to: &str) -> Result<(), StorageError> {
        let (from, to) = (self.full(from)?, self.full(to)?);
        Ok(self.disk.store.copy(&from, &to).await?)
    }

    /// Every file below a directory, also in those inside it. Empty for all.
    pub async fn list(&self, directory: &str) -> Result<Vec<StoredFile>, StorageError> {
        let below = if directory.is_empty() {
            self.disk.prefix.clone()
        } else {
            self.full(directory)?
        };
        let below = (!below.is_root()).then_some(below);
        let found = self.disk.store.list(below.as_ref());
        let mut files: Vec<StoredFile> = found
            .map_ok(|file| self.described(file))
            .try_collect()
            .await?;
        files.sort_by(|left, right| left.path.cmp(&right.path));
        Ok(files)
    }

    /// An address where anybody can read the file until the time is over, such
    /// as for a link in a mail.
    ///
    /// For S3, Azure and Google Cloud it is an address of the service, so the
    /// file does not go through the application. Otherwise it is a path in the
    /// application, such as `/storage/default/a.pdf?expires=…`.
    pub async fn link(&self, path: &str, lasts: Duration) -> Result<String, StorageError> {
        match &self.disk.signer {
            Some(sign) => Ok(sign(self.full(path)?, lasts).await?),
            None => {
                self.full(path)?;
                Ok(self.disk.links.make(&self.disk.name, path, lasts))
            }
        }
    }

    pub(crate) fn disk_named(&self, name: &str) -> Option<&Self> {
        if self.disk.name == name {
            return Some(self);
        }
        self.disks.get(name)
    }

    pub(crate) fn links(&self) -> &links::Links {
        &self.disk.links
    }

    fn full(&self, path: &str) -> Result<Path, StorageError> {
        let wrong = || StorageError::Path(path.to_owned());
        // `parse` refuses `..`, `//` and characters that have a meaning.
        let parsed = Path::parse(path).map_err(|_| wrong())?;
        if parsed.is_root() || path.starts_with('/') || path.contains('\\') {
            return Err(wrong());
        }
        Ok(self.disk.prefix.parts().chain(parsed.parts()).collect())
    }

    fn described(&self, file: ObjectMeta) -> StoredFile {
        let path = match file.location.prefix_match(&self.disk.prefix) {
            Some(rest) => rest.collect::<Path>().to_string(),
            None => file.location.to_string(),
        };
        StoredFile {
            path,
            bytes: file.size,
            changed: file.last_modified.timestamp_millis(),
        }
    }

    async fn is_healthy(&self) -> bool {
        self.info("scafra-health-check").await.is_ok()
    }
}

/// A file that is being made. It is stored by [`StorageWriter::finish`], and
/// dropping it leaves nothing.
pub struct StorageWriter {
    storage: Storage,
    path: String,
    target: Option<BufWriter>,
    bytes: u64,
}

impl std::fmt::Debug for StorageWriter {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("StorageWriter")
            .field("path", &self.path)
            .field("bytes", &self.bytes)
            .finish_non_exhaustive()
    }
}

impl StorageWriter {
    /// Adds to the end of the file.
    pub async fn write(&mut self, piece: impl Into<Bytes>) -> Result<(), StorageError> {
        let piece = piece.into();
        self.bytes += piece.len() as u64;
        if let Some(target) = &mut self.target {
            target.put(piece).await?;
        }
        Ok(())
    }

    /// Makes the file visible. Without it nothing is kept.
    pub async fn finish(mut self) -> Result<StoredFile, StorageError> {
        use tokio::io::AsyncWriteExt;
        if let Some(target) = &mut self.target {
            target.shutdown().await.map_err(|error| {
                match error.downcast::<object_store::Error>() {
                    Ok(error) => error.into(),
                    Err(error) => StorageError::Failed(object_store::Error::Generic {
                        store: "storage",
                        source: Box::new(error),
                    }),
                }
            })?;
        }
        self.target = None;
        let file = self.storage.info(&self.path).await?;
        file.ok_or(StorageError::NotFound)
    }
}

impl Drop for StorageWriter {
    fn drop(&mut self) {
        let Some(mut target) = self.target.take() else {
            return;
        };
        // Otherwise a bucket keeps, and charges for, the parts that arrived.
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                if let Err(error) = target.abort().await {
                    tracing::warn!(%error, "the parts of an unfinished file were not removed");
                }
            });
        }
    }
}

impl AsyncResource for Storage {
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
pub async fn storage(
    settings: Settings<StorageSettings>,
    clock: Clock,
    extension: Extension,
) -> Result<Storage, StorageError> {
    let storage = open::open(&settings, clock, &extension)?;
    for (name, disk) in [("storage".to_owned(), storage.clone())].into_iter().chain(
        storage
            .disks
            .iter()
            .map(|(name, disk)| (format!("storage:{name}"), disk.clone())),
    ) {
        extension.health_check(name, move || {
            let disk = disk.clone();
            async move { disk.is_healthy().await }
        });
    }
    Ok(storage)
}

scafra::module!();
