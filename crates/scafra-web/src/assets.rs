//! Files that every page uses: styles, scripts and pictures.
//!
//! What is in the directory `static` of the application is part of the program
//! and answers under `/static`. [`asset`] gives the address with a version, so
//! a browser keeps the file for a year and gets a changed one at once.

use std::{
    borrow::Cow,
    collections::HashMap,
    hash::{Hash, Hasher},
    path::{Component, Path, PathBuf},
    sync::{Mutex, OnceLock, PoisonError},
    time::SystemTime,
};

use axum::{
    body::{Body, Bytes},
    extract::Path as UrlPath,
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Router,
};

/// The files of one application, emitted by `#[scafra::main]`.
#[doc(hidden)]
pub struct AssetDirectory {
    /// Read again for each request in debug builds.
    pub directory: Option<&'static str>,
    /// Name with `/` and content, in release builds.
    pub files: &'static [(&'static str, &'static [u8])],
}

inventory::collect!(AssetDirectory);

const PREFIX: &str = "/static";

/// Browsers and robots look for these at the top.
const AT_THE_TOP: [&str; 2] = ["favicon.ico", "robots.txt"];

const FOREVER: HeaderValue = HeaderValue::from_static("public, max-age=31536000, immutable");
/// Kept, but asked for each time. The answer is mostly 304.
const ASK: HeaderValue = HeaderValue::from_static("no-cache");

#[derive(Clone)]
struct Asset {
    content: Bytes,
    version: String,
}

fn version_of(content: &[u8]) -> String {
    let mut hasher = std::hash::DefaultHasher::new();
    content.hash(&mut hasher);
    format!("{:016x}", hasher.finish())[..12].to_owned()
}

/// The address of a file in `static`, such as `/static/app.3f2a9c1b04de.css`.
/// The same address always has the same content.
///
/// A name that is not there is returned without a version, and logged.
pub fn asset(name: &str) -> String {
    let name = name.trim_start_matches('/');
    match find(name) {
        Some(asset) => format!("{PREFIX}/{}", with_version(name, &asset.version)),
        None => {
            tracing::warn!(name, "there is no such file in `static`");
            format!("{PREFIX}/{name}")
        }
    }
}

fn with_version(name: &str, version: &str) -> String {
    let (directory, file) = name
        .rsplit_once('/')
        .map_or(("", name), |(directory, file)| {
            (&name[..=directory.len()], file)
        });
    match file.split_once('.') {
        Some((stem, extension)) => format!("{directory}{stem}.{version}.{extension}"),
        None => format!("{directory}{file}.{version}"),
    }
}

/// The name and the version in an address, when it can have one.
fn without_version(name: &str) -> Option<(String, &str)> {
    let start = name.rfind('/').map_or(0, |index| index + 1);
    let (directory, file) = name.split_at(start);
    let mut parts = file.splitn(3, '.');
    let (stem, version, extension) = (parts.next()?, parts.next()?, parts.next());
    let is_version = version.len() == 12
        && version
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
    is_version.then(|| {
        let extension = extension.map_or(String::new(), |extension| format!(".{extension}"));
        (format!("{directory}{stem}{extension}"), version)
    })
}

fn find(name: &str) -> Option<Asset> {
    inventory::iter::<AssetDirectory>().find_map(|directory| match directory.directory {
        Some(root) => read(Path::new(root), name),
        None => embedded().get(name).cloned(),
    })
}

/// The versions are computed once.
fn embedded() -> &'static HashMap<&'static str, Asset> {
    static EMBEDDED: OnceLock<HashMap<&'static str, Asset>> = OnceLock::new();
    EMBEDDED.get_or_init(|| {
        inventory::iter::<AssetDirectory>()
            .flat_map(|directory| directory.files)
            .map(|(name, content)| {
                let asset = Asset {
                    content: Bytes::from_static(content),
                    version: version_of(content),
                };
                (*name, asset)
            })
            .collect()
    })
}

/// Files that begin with a dot, and everything outside the directory, are not
/// there.
fn read(root: &Path, name: &str) -> Option<Asset> {
    type Known = HashMap<PathBuf, (SystemTime, u64, Asset)>;
    static KNOWN: Mutex<Option<Known>> = Mutex::new(None);

    let relative = Path::new(name);
    let is_plain = relative.components().all(|component| {
        matches!(component, Component::Normal(part) if !part.to_string_lossy().starts_with('.'))
    });
    if name.is_empty() || !is_plain || name.contains('\\') {
        return None;
    }
    // Links are not followed, as in a release build.
    let path = root.canonicalize().ok()?.join(relative);
    if path.canonicalize().ok()? != path {
        return None;
    }
    let metadata = path.metadata().ok().filter(std::fs::Metadata::is_file)?;
    let changed = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
    let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    let known = known.get_or_insert_with(HashMap::new);
    if let Some((time, length, asset)) = known.get(&path) {
        if *time == changed && *length == metadata.len() {
            return Some(asset.clone());
        }
    }
    let content = Bytes::from(std::fs::read(&path).ok()?);
    let asset = Asset {
        version: version_of(&content),
        content,
    };
    known.insert(path, (changed, metadata.len(), asset.clone()));
    Some(asset)
}

/// The routes, when the application has a directory. They are open to everyone.
pub(crate) fn router(taken: &[crate::RouteMetadata]) -> Option<Router> {
    inventory::iter::<AssetDirectory>().next()?;
    let mut router =
        Router::new().route(
            &format!("{PREFIX}/{{*name}}"),
            get(
                |UrlPath(name): UrlPath<String>, headers: HeaderMap| async move {
                    serve(&name, &headers)
                },
            ),
        );
    for name in AT_THE_TOP {
        let path = format!("/{name}");
        let is_free = taken
            .iter()
            .all(|route| crate::join_paths(route.prefix, route.path) != path);
        if is_free && find(name).is_some() {
            router = router.route(
                &path,
                get(move |headers: HeaderMap| async move { serve(name, &headers) }),
            );
        }
    }
    Some(router)
}

fn serve(name: &str, headers: &HeaderMap) -> Response {
    let versioned = without_version(name).and_then(|(plain, version)| {
        find(&plain).map(|asset| (plain, asset.version == version, asset))
    });
    let (name, is_current, asset) = match versioned {
        Some((plain, is_current, asset)) => (Cow::Owned(plain), is_current, asset),
        None => match find(name) {
            Some(asset) => (Cow::Borrowed(name), false, asset),
            None => return crate::AppError::NotFound.into_response(),
        },
    };
    // Weak, because the answer can be compressed on the way.
    let tag = format!("W/\"{}\"", asset.version);
    let same = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|tags| {
            tags.split(',')
                .any(|given| given.trim().trim_start_matches("W/") == &tag[2..])
        });
    let mut response = if same {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        Body::from(asset.content).into_response()
    };
    let headers = response.headers_mut();
    if !same {
        let content_type = HeaderValue::from_static(content_type(&name));
        headers.insert(header::CONTENT_TYPE, content_type);
    }
    // An old address can get a new file during a rollout, but not for a year.
    headers.insert(
        header::CACHE_CONTROL,
        if is_current { FOREVER } else { ASK },
    );
    if let Ok(tag) = HeaderValue::from_str(&tag) {
        headers.insert(header::ETAG, tag);
    }
    response
}

/// The type of a file by the end of its name.
pub fn content_type(name: &str) -> &'static str {
    let extension = name.rsplit_once('.').map_or("", |(_, extension)| extension);
    match extension.to_ascii_lowercase().as_str() {
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "html" | "htm" => "text/html; charset=utf-8",
        "json" | "map" => "application/json",
        "webmanifest" => "application/manifest+json",
        "txt" | "md" => "text/plain; charset=utf-8",
        "xml" => "text/xml; charset=utf-8",
        "csv" => "text/csv; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "wasm" => "application/wasm",
        "pdf" => "application/pdf",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_go_into_the_name_and_out_again() {
        for name in ["app.css", "js/app.min.js", "a.b/LICENSE"] {
            let versioned = with_version(name, "0123456789ab");
            assert_ne!(versioned, name);
            assert_eq!(
                without_version(&versioned),
                Some((name.to_owned(), "0123456789ab"))
            );
            assert_eq!(without_version(name), None);
        }
        assert_eq!(
            with_version("js/app.min.js", "0123456789ab"),
            "js/app.0123456789ab.min.js"
        );
    }

    #[test]
    fn only_files_in_the_directory_are_found() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        assert!(read(&root, "assets.rs").is_some());
        for name in [
            "",
            "../Cargo.toml",
            "/etc/passwd",
            ".hidden",
            "x/../assets.rs",
        ] {
            assert!(read(&root, name).is_none(), "{name}");
        }
    }
}
