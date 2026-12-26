//! Files that pass through the application without being held in memory.

use std::{
    io,
    path::{Path, PathBuf},
    pin::Pin,
    task::{Context, Poll},
};

use axum::{
    body::{Body, Bytes},
    extract::{FromRequest, Request},
    http::{header, HeaderValue},
    response::{IntoResponse, Response},
};
use http_body::Body as _;
use tokio::io::{AsyncRead, AsyncWriteExt, ReadBuf};

use crate::{AppError, Problem};

/// The body of a request, read piece by piece.
///
/// ```
/// use scafra_web::{AppError, NoContent, Upload};
///
/// async fn receive(upload: Upload) -> Result<NoContent, AppError> {
///     upload.save("report.pdf").await?;
///     Ok(NoContent)
/// }
/// ```
///
/// `#[limits(body = "2GB", timeout = "10m")]` on the route makes room for large
/// files.
#[derive(Debug)]
pub struct Upload {
    body: Body,
    content_type: Option<String>,
}

impl<S: Send + Sync> FromRequest<S> for Upload {
    type Rejection = std::convert::Infallible;

    async fn from_request(request: Request, _state: &S) -> Result<Self, Self::Rejection> {
        let content_type = request
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        Ok(Self {
            body: request.into_body(),
            content_type,
        })
    }
}

impl Upload {
    /// What the client says the file is. Do not trust it.
    pub fn content_type(&self) -> Option<&str> {
        self.content_type.as_deref()
    }

    /// The next piece, or `None` at the end.
    pub async fn chunk(&mut self) -> Result<Option<Bytes>, UploadError> {
        loop {
            let frame =
                std::future::poll_fn(|context| Pin::new(&mut self.body).poll_frame(context)).await;
            match frame {
                None => return Ok(None),
                Some(Err(error)) => return Err(UploadError::from_body(&error)),
                Some(Ok(frame)) => {
                    if let Ok(data) = frame.into_data() {
                        return Ok(Some(data));
                    }
                }
            }
        }
    }

    /// Writes the file and returns its size. The file appears when it is
    /// complete, so an interrupted upload leaves nothing.
    ///
    /// Never use a name from the client as a path.
    pub async fn save(mut self, path: impl AsRef<Path>) -> Result<u64, UploadError> {
        let mut file = PartialFile::create(path.as_ref()).await?;
        while let Some(chunk) = self.chunk().await? {
            file.write(&chunk).await?;
        }
        Ok(file.finish().await?)
    }
}

/// A form with files, `multipart/form-data`.
///
/// ```
/// use scafra_web::{AppError, Multipart};
///
/// async fn receive(mut form: Multipart) -> Result<String, AppError> {
///     let mut title = String::new();
///     while let Some(part) = form.next().await? {
///         match part.name() {
///             "title" => title = part.text().await?,
///             "file" => {
///                 part.save("picture.png").await?;
///             }
///             _ => {}
///         }
///     }
///     Ok(title)
/// }
/// ```
#[derive(Debug)]
pub struct Multipart(axum::extract::Multipart);

impl<S: Send + Sync> FromRequest<S> for Multipart {
    type Rejection = Response;

    async fn from_request(request: Request, state: &S) -> Result<Self, Response> {
        axum::extract::Multipart::from_request(request, state)
            .await
            .map(Self)
            .map_err(|_| {
                Problem::new(415, "unsupported_media_type")
                    .detail("Send a form as `multipart/form-data`.")
                    .into_response()
            })
    }
}

impl Multipart {
    /// The next field of the form. The rest of the previous one is skipped.
    pub async fn next(&mut self) -> Result<Option<Part<'_>>, UploadError> {
        Ok(self.0.next_field().await?.map(Part))
    }
}

/// One field of a form.
#[derive(Debug)]
pub struct Part<'a>(axum::extract::multipart::Field<'a>);

impl Part<'_> {
    /// The name in the form. Empty when the client left it out.
    pub fn name(&self) -> &str {
        self.0.name().unwrap_or_default()
    }

    /// The name the file has at the client. Never use it as a path.
    pub fn file_name(&self) -> Option<&str> {
        self.0.file_name()
    }

    /// What the client says the file is. Do not trust it.
    pub fn content_type(&self) -> Option<&str> {
        self.0.content_type()
    }

    /// The next piece of the file. `None` at the end.
    pub async fn chunk(&mut self) -> Result<Option<Bytes>, UploadError> {
        Ok(self.0.chunk().await?)
    }

    /// The whole value in memory, for the small fields of a form.
    pub async fn text(self) -> Result<String, UploadError> {
        Ok(self.0.text().await?)
    }

    /// Writes the file and returns its size. See [`Upload::save`].
    pub async fn save(mut self, path: impl AsRef<Path>) -> Result<u64, UploadError> {
        let mut file = PartialFile::create(path.as_ref()).await?;
        while let Some(chunk) = self.chunk().await? {
            file.write(&chunk).await?;
        }
        Ok(file.finish().await?)
    }
}

/// What a client sends, piece by piece: an [`Upload`] or a [`Part`] of a form.
pub trait Pieces: Send {
    /// The next piece, or `None` at the end.
    fn piece(
        &mut self,
    ) -> impl std::future::Future<Output = Result<Option<Bytes>, UploadError>> + Send;
}

impl Pieces for Upload {
    async fn piece(&mut self) -> Result<Option<Bytes>, UploadError> {
        self.chunk().await
    }
}

impl Pieces for Part<'_> {
    async fn piece(&mut self) -> Result<Option<Bytes>, UploadError> {
        self.chunk().await
    }
}

/// Why an upload stopped.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum UploadError {
    /// It is larger than the route allows.
    #[error("the upload is larger than the route accepts")]
    TooLarge,
    /// The client went away or sent something that is not a form.
    #[error("the upload could not be read")]
    Interrupted,
    /// It could not be written to the disk.
    #[error("the file could not be written: {0}")]
    Write(#[from] io::Error),
}

impl UploadError {
    fn from_body(error: &(dyn std::error::Error + 'static)) -> Self {
        let mut cause = Some(error);
        while let Some(error) = cause {
            if error.is::<http_body_util::LengthLimitError>() {
                return Self::TooLarge;
            }
            cause = error.source();
        }
        Self::Interrupted
    }
}

impl From<axum::extract::multipart::MultipartError> for UploadError {
    fn from(error: axum::extract::multipart::MultipartError) -> Self {
        if error.status() == axum::http::StatusCode::PAYLOAD_TOO_LARGE {
            Self::TooLarge
        } else {
            Self::from_body(&error)
        }
    }
}

impl From<UploadError> for AppError {
    fn from(error: UploadError) -> Self {
        match error {
            UploadError::TooLarge => Self::Problem(
                Problem::new(413, "payload_too_large").detail("The upload is too large."),
            ),
            UploadError::Interrupted => Self::Problem(
                Problem::new(400, "upload_interrupted").detail("The upload could not be read."),
            ),
            UploadError::Write(error) => Self::internal(error),
        }
    }
}

impl IntoResponse for UploadError {
    fn into_response(self) -> Response {
        AppError::from(self).into_response()
    }
}

/// A file with another name until it is complete.
struct PartialFile {
    file: Option<tokio::fs::File>,
    temporary: PathBuf,
    target: PathBuf,
    size: u64,
}

impl PartialFile {
    async fn create(target: &Path) -> io::Result<Self> {
        let name = target.file_name().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "the path has no file name")
        })?;
        let unique = scafra_foundation::correlation::random_id();
        let mut temporary = std::ffi::OsString::from(".");
        temporary.push(name);
        temporary.push(format!(".{unique}.part"));
        let temporary = target.with_file_name(temporary);
        let file = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .await?;
        Ok(Self {
            file: Some(file),
            temporary,
            target: target.to_owned(),
            size: 0,
        })
    }

    async fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        if let Some(file) = &mut self.file {
            file.write_all(bytes).await?;
            self.size += bytes.len() as u64;
        }
        Ok(())
    }

    async fn finish(mut self) -> io::Result<u64> {
        if let Some(mut file) = self.file.take() {
            file.flush().await?;
            file.sync_all().await?;
            drop(file);
            if let Err(error) = tokio::fs::rename(&self.temporary, &self.target).await {
                self.remove();
                return Err(error);
            }
        }
        Ok(self.size)
    }

    fn remove(&self) {
        // The name is only used here, so a file that is gone is no problem.
        let _ = std::fs::remove_file(&self.temporary);
    }
}

impl Drop for PartialFile {
    fn drop(&mut self) {
        // Still here when the upload failed or the request was cancelled.
        if self.file.take().is_some() {
            self.remove();
        }
    }
}

/// An answer that is read piece by piece.
///
/// ```
/// use scafra_web::{AppError, Download};
///
/// async fn report() -> Result<Download, AppError> {
///     Ok(Download::file("report.pdf").await?.name("Report 2026.pdf"))
/// }
/// ```
pub struct Download {
    reader: Pin<Box<dyn AsyncRead + Send>>,
    length: Option<u64>,
    content_type: Option<String>,
    name: Option<String>,
}

impl std::fmt::Debug for Download {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Download")
            .field("length", &self.length)
            .field("content_type", &self.content_type)
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// Large enough for few system calls, small enough for many downloads at once.
const PIECE: usize = 64 * 1024;

impl Download {
    /// A file on disk. A missing file is 404.
    pub async fn file(path: impl AsRef<Path>) -> Result<Self, AppError> {
        let not_found = |error: io::Error| {
            if error.kind() == io::ErrorKind::NotFound {
                AppError::NotFound
            } else {
                AppError::internal(error)
            }
        };
        let file = tokio::fs::File::open(path).await.map_err(not_found)?;
        let metadata = file.metadata().await.map_err(not_found)?;
        if !metadata.is_file() {
            return Err(AppError::NotFound);
        }
        let mut download = Self::reader(file);
        download.length = Some(metadata.len());
        Ok(download)
    }

    /// Anything that can be read, for example an object in a bucket.
    pub fn reader(reader: impl AsyncRead + Send + 'static) -> Self {
        Self {
            reader: Box::pin(reader),
            length: None,
            content_type: None,
            name: None,
        }
    }

    /// The size, when it is known. The client then sees how much is left.
    pub fn length(mut self, bytes: u64) -> Self {
        self.length = Some(bytes);
        self
    }

    /// `application/octet-stream` without it.
    pub fn content_type(mut self, content_type: impl Into<String>) -> Self {
        self.content_type = Some(content_type.into());
        self
    }

    /// Makes a browser save the file under this name instead of showing it.
    pub fn name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }
}

impl IntoResponse for Download {
    fn into_response(self) -> Response {
        let mut response = Response::new(Body::new(DownloadBody {
            reader: Some(self.reader),
            remaining: self.length,
            buffer: Vec::new(),
        }));
        let headers = response.headers_mut();
        let content_type = self
            .content_type
            .and_then(|value| HeaderValue::from_str(&value).ok())
            .unwrap_or(HeaderValue::from_static("application/octet-stream"));
        headers.insert(header::CONTENT_TYPE, content_type);
        if let Some(name) = self.name {
            if let Ok(value) = HeaderValue::from_str(&attachment(&name)) {
                headers.insert(header::CONTENT_DISPOSITION, value);
            }
        }
        response
    }
}

/// RFC 6266: a plain name for old clients, and the exact one encoded.
fn attachment(name: &str) -> String {
    let plain = name
        .chars()
        .map(|character| match character {
            '"' | '\\' | '/' => '_',
            character if character.is_ascii_graphic() || character == ' ' => character,
            _ => '_',
        })
        .collect::<String>();
    let mut encoded = String::new();
    for byte in name.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_') {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    format!("attachment; filename=\"{plain}\"; filename*=UTF-8''{encoded}")
}

/// Turns a reader into a response body.
struct DownloadBody {
    reader: Option<Pin<Box<dyn AsyncRead + Send>>>,
    /// Known when the size was known at the start.
    remaining: Option<u64>,
    buffer: Vec<u8>,
}

impl http_body::Body for DownloadBody {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Option<Result<http_body::Frame<Bytes>, io::Error>>> {
        let this = &mut *self;
        let Some(reader) = &mut this.reader else {
            return Poll::Ready(None);
        };
        // A file that grows while it is sent ends where it was at the start.
        let size = this
            .remaining
            .map_or(PIECE, |remaining| remaining.min(PIECE as u64) as usize);
        if size == 0 {
            this.reader = None;
            return Poll::Ready(None);
        }
        this.buffer.resize(size, 0);
        let mut buffer = ReadBuf::new(&mut this.buffer);
        let result = match reader.as_mut().poll_read(context, &mut buffer) {
            Poll::Pending => return Poll::Pending,
            Poll::Ready(result) => result,
        };
        let filled = buffer.filled().len();
        if let Err(error) = result {
            this.reader = None;
            return Poll::Ready(Some(Err(error)));
        }
        if filled == 0 {
            this.reader = None;
            return match this.remaining {
                None => Poll::Ready(None),
                Some(_) => Poll::Ready(Some(Err(io::ErrorKind::UnexpectedEof.into()))),
            };
        }
        let mut piece = std::mem::take(&mut this.buffer);
        piece.truncate(filled);
        if let Some(remaining) = &mut this.remaining {
            *remaining -= filled as u64;
        }
        Poll::Ready(Some(Ok(http_body::Frame::data(piece.into()))))
    }

    fn is_end_stream(&self) -> bool {
        self.reader.is_none() || self.remaining == Some(0)
    }

    fn size_hint(&self) -> http_body::SizeHint {
        self.remaining
            .map(http_body::SizeHint::with_exact)
            .unwrap_or_default()
    }
}

#[cfg(feature = "openapi")]
mod descriptions {
    use scafra_openapi::{ApiInput, ApiOutput, Operation};

    use super::*;

    impl ApiInput for Upload {
        fn describe_input(operation: &mut Operation<'_>) {
            operation.file_body("application/octet-stream");
        }
    }

    impl ApiInput for Multipart {
        fn describe_input(operation: &mut Operation<'_>) {
            operation.file_body("multipart/form-data");
        }
    }

    impl ApiOutput for Download {
        fn describe_output(operation: &mut Operation<'_>) {
            operation.file_response(200, "OK");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_downloads_cannot_break_the_header() {
        assert_eq!(
            attachment("a\"b\r\nX: é.pdf"),
            "attachment; filename=\"a_b__X: _.pdf\"; filename*=UTF-8''a%22b%0D%0AX%3A%20%C3%A9.pdf"
        );
    }

    #[tokio::test]
    async fn an_interrupted_upload_leaves_no_file() {
        let directory = std::env::temp_dir().join(format!("scafra-files-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let upload = |body| Upload {
            body,
            content_type: None,
        };
        let failing = Body::new(DownloadBody {
            reader: Some(Box::pin(io::Cursor::new(vec![1; 10]))),
            remaining: Some(20),
            buffer: Vec::new(),
        });
        let error = upload(failing).save(directory.join("a")).await.unwrap_err();
        assert!(matches!(error, UploadError::Interrupted));
        assert_eq!(std::fs::read_dir(&directory).unwrap().count(), 0);
        let size = upload(Body::from("hello"))
            .save(directory.join("a"))
            .await
            .unwrap();
        assert_eq!(size, 5);
        assert_eq!(std::fs::read(directory.join("a")).unwrap(), b"hello");
        assert_eq!(std::fs::read_dir(&directory).unwrap().count(), 1);
        std::fs::remove_dir_all(&directory).unwrap();
    }
}
