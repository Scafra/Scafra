//! Chooses between versions of the same route.
//!
//! Every version has its own path inside the application, for example
//! `/v2/orders`. When clients write the version somewhere else, the request is
//! moved to that path before routing.

use std::{
    borrow::Cow,
    collections::BTreeSet,
    convert::Infallible,
    sync::Arc,
    time::{Duration, UNIX_EPOCH},
};

use axum::{
    extract::Request,
    http::{header, uri::PathAndQuery, HeaderName, HeaderValue, Uri},
    response::{IntoResponse, Response},
    Router,
};
use tower::{service_fn, ServiceExt};

use crate::{
    join_paths,
    registration::{RouteMetadata, VersionedRoute},
    Problem,
};

/// Where a client writes the version.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum VersionStrategy {
    /// In the path, at `{version}`.
    #[default]
    Path,
    /// In this header.
    Header(HeaderName),
    /// In this part of the query.
    Query(String),
    /// A `version` parameter or a `.v2` suffix in `Accept`.
    MediaType,
}

/// A version that clients should stop using. Times are seconds since 1970.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Deprecation {
    /// The version that clients should leave.
    pub version: u32,
    /// Since when, in seconds since 1970.
    pub since: u64,
    /// When it ends, in seconds since 1970.
    pub sunset: Option<u64>,
    /// Where clients read more.
    pub link: Option<String>,
}

/// How a client chooses a version of the API.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Versioning {
    /// Where the client says which one it wants.
    pub strategy: VersionStrategy,
    /// The version for a client that says nothing.
    pub default: Option<u32>,
    /// The versions that clients should leave.
    pub deprecated: Vec<Deprecation>,
}

/// The length of `prefix` with the version in it.
#[doc(hidden)]
pub const fn versioned_length(prefix: &str, version: u32) -> usize {
    if version == 0 {
        return prefix.len();
    }
    let marker = match version_marker(prefix.as_bytes()) {
        Some(_) => MARKER.len(),
        None => 0,
    };
    // Without a marker, `/v2` comes first.
    let added = digits(version) + if marker == 0 { 2 } else { 1 };
    prefix.len() - marker + added
}

/// `/api/{version}/orders` becomes `/api/v2/orders`, and `/orders` becomes
/// `/v2/orders`.
#[doc(hidden)]
pub const fn versioned<const N: usize>(prefix: &str, version: u32) -> [u8; N] {
    let prefix = prefix.as_bytes();
    let mut result = [b'/'; N];
    let marker = if version == 0 {
        None
    } else {
        version_marker(prefix)
    };
    let (mut read, mut written) = (0, 0);
    if let Some(position) = marker {
        while read < position {
            result[written] = prefix[read];
            read += 1;
            written += 1;
        }
        read += MARKER.len();
    } else if version != 0 {
        written = 1;
    }
    if version != 0 {
        result[written] = b'v';
        let length = digits(version);
        let (mut rest, mut index) = (version, length);
        while index > 0 {
            result[written + index] = b'0' + (rest % 10) as u8;
            rest /= 10;
            index -= 1;
        }
        written += 1 + length;
    }
    while read < prefix.len() {
        result[written] = prefix[read];
        read += 1;
        written += 1;
    }
    result
}

const MARKER: &[u8] = b"{version}";

const fn digits(mut number: u32) -> usize {
    let mut count = 1;
    while number >= 10 {
        number /= 10;
        count += 1;
    }
    count
}

const fn version_marker(text: &[u8]) -> Option<usize> {
    let mut start = 0;
    while start + MARKER.len() <= text.len() {
        let mut index = 0;
        while index < MARKER.len() && text[start + index] == MARKER[index] {
            index += 1;
        }
        if index == MARKER.len() {
            return Some(start);
        }
        start += 1;
    }
    None
}

/// The prefix of a route in one version of the API, known while compiling.
#[doc(hidden)]
#[macro_export]
macro_rules! __versioned_prefix {
    ($prefix:expr, $version:expr) => {{
        const PREFIX: &str = $prefix;
        const VERSION: u32 = $version;
        const BYTES: [u8; $crate::__private::versioned_length(PREFIX, VERSION)] =
            $crate::__private::versioned(PREFIX, VERSION);
        const TEXT: &str = match ::core::str::from_utf8(&BYTES) {
            Ok(text) => text,
            Err(_) => PREFIX,
        };
        TEXT
    }};
}

/// One version of one path.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Entry {
    /// What a client asks for when the version is not in the path.
    pub(crate) public: String,
    pub(crate) version: u32,
    pub(crate) internal: String,
}

/// `None` for a route without a version.
pub(crate) fn entry(route: &RouteMetadata) -> Option<Entry> {
    inventory::iter::<VersionedRoute>()
        .find(|versioned| {
            versioned.version != 0
                && versioned.controller == route.controller
                && versioned.method == route.method
                && versioned.prefix == route.prefix
                && versioned.path == route.path
        })
        .map(|versioned| {
            let public = join_paths(versioned.written_prefix, versioned.written_path)
                .replace("/{version}", "");
            Entry {
                public: if public.is_empty() {
                    "/".to_owned()
                } else {
                    public
                },
                version: versioned.version,
                internal: join_paths(route.prefix, route.path),
            }
        })
}

struct Table {
    versioning: Versioning,
    entries: Vec<Entry>,
}

/// Puts the choice of version in front of the router.
pub(crate) fn install(router: Router, routes: &[RouteMetadata], versioning: &Versioning) -> Router {
    let entries = routes.iter().filter_map(entry).collect::<BTreeSet<_>>();
    let in_path = versioning.strategy == VersionStrategy::Path;
    if entries.is_empty() || (in_path && versioning.deprecated.is_empty()) {
        return router;
    }
    let mut entries = entries.into_iter().collect::<Vec<_>>();
    // A path without parameters is the better match.
    entries.sort_by_key(|entry| entry.public.matches('{').count());
    let table = Arc::new(Table {
        versioning: versioning.clone(),
        entries,
    });
    Router::new().fallback_service(service_fn(move |request: Request| {
        let table = Arc::clone(&table);
        let router = router.clone();
        async move { Ok::<_, Infallible>(table.answer(router, request).await) }
    }))
}

/// Why no version could be chosen. It travels with the request, so the answer
/// gets the headers, the log and the form of every other answer.
#[derive(Clone)]
struct Refused(Problem);

pub(crate) fn refused(request: &Request) -> Option<Response> {
    let Refused(problem) = request.extensions().get::<Refused>()?;
    Some(problem.clone().into_response())
}

impl Table {
    async fn answer(&self, router: Router, mut request: Request) -> Response {
        let path = request.uri().path();
        let (mut refused, mut varies) = (None, false);
        let version = if self.versioning.strategy == VersionStrategy::Path {
            self.entries
                .iter()
                .find(|entry| matches(&entry.internal, path).is_some())
                .map(|entry| entry.version)
        } else {
            let offered = self
                .entries
                .iter()
                .filter(|entry| matches(&entry.public, path).is_some())
                .collect::<Vec<_>>();
            if offered.is_empty() {
                if self
                    .entries
                    .iter()
                    .any(|entry| matches(&entry.internal, path).is_some())
                {
                    // The path is a detail of this application.
                    refused = Some(Problem::new(404, "not_found"));
                }
                None
            } else {
                let chosen = match self.wanted(&request) {
                    Ok(wanted) => wanted
                        .and_then(|wanted| offered.iter().find(|entry| entry.version == wanted)),
                    Err(()) => None,
                };
                match chosen {
                    Some(chosen) if move_to(&mut request, chosen) => Some(chosen.version),
                    Some(_) => {
                        refused = Some(Problem::new(404, "not_found"));
                        None
                    }
                    None => {
                        varies = true;
                        refused = Some(self.unknown_version(&offered));
                        None
                    }
                }
            }
        };
        if let Some(problem) = refused {
            request.extensions_mut().insert(Refused(problem));
        }
        let mut response = match router.oneshot(request).await {
            Ok(response) => response,
            Err(error) => match error {},
        };
        if let Some(version) = version {
            self.describe(version, &mut response);
        } else if varies {
            self.vary(&mut response);
        }
        response
    }

    /// `Err` when the client wrote something that is not a version.
    fn wanted(&self, request: &Request) -> Result<Option<u32>, ()> {
        let given: Option<Cow<'_, str>> = match &self.versioning.strategy {
            VersionStrategy::Path => None,
            VersionStrategy::Header(name) => match request.headers().get(name) {
                Some(value) => Some(value.to_str().map_err(|_| ())?.into()),
                None => None,
            },
            VersionStrategy::Query(name) => {
                form_urlencoded::parse(request.uri().query().unwrap_or_default().as_bytes())
                    .find(|(key, _)| key == name)
                    .map(|(_, value)| value)
            }
            VersionStrategy::MediaType => request
                .headers()
                .get_all(header::ACCEPT)
                .iter()
                .filter_map(|value| value.to_str().ok())
                .find_map(version_in_accept)
                .map(Cow::from),
        };
        match given {
            None => Ok(self.versioning.default),
            Some(given) => {
                let given = given.trim();
                let number = given.strip_prefix(['v', 'V']).unwrap_or(given);
                number.parse().map(Some).map_err(|_| ())
            }
        }
    }

    fn unknown_version(&self, offered: &[&Entry]) -> Problem {
        let versions = offered
            .iter()
            .map(|entry| entry.version)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|version| version.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        let place = match &self.versioning.strategy {
            VersionStrategy::Path => "the path".to_owned(),
            VersionStrategy::Header(name) => format!("the header `{name}`"),
            VersionStrategy::Query(name) => format!("the query parameter `{name}`"),
            VersionStrategy::MediaType => "`Accept`, as `application/json; version=1`".to_owned(),
        };
        Problem::new(400, "unsupported_api_version").detail(format!(
            "This address has these versions: {versions}. Write one in {place}."
        ))
    }

    fn vary(&self, response: &mut Response) {
        let name = match &self.versioning.strategy {
            VersionStrategy::Path | VersionStrategy::Query(_) => return,
            VersionStrategy::Header(name) => HeaderValue::from(name.clone()),
            VersionStrategy::MediaType => HeaderValue::from(header::ACCEPT),
        };
        response.headers_mut().append(header::VARY, name);
    }

    fn describe(&self, version: u32, response: &mut Response) {
        self.vary(response);
        let Some(deprecated) = self
            .versioning
            .deprecated
            .iter()
            .find(|deprecated| deprecated.version == version)
        else {
            return;
        };
        let link = deprecated
            .link
            .as_ref()
            .map(|link| format!("<{link}>; rel=\"deprecation\"; type=\"text/html\""));
        let sunset = deprecated
            .sunset
            .and_then(|seconds| UNIX_EPOCH.checked_add(Duration::from_secs(seconds)))
            .map(httpdate::fmt_http_date);
        for (name, value) in [
            ("deprecation", Some(format!("@{}", deprecated.since))),
            ("sunset", sunset),
            ("link", link),
        ] {
            if let Some(value) = value.and_then(|value| HeaderValue::from_str(&value).ok()) {
                response
                    .headers_mut()
                    .append(HeaderName::from_static(name), value);
            }
        }
    }
}

/// `application/json; version=2` or `application/vnd.shop.v2+json`.
fn version_in_accept(accept: &str) -> Option<String> {
    accept.split(',').find_map(|media| {
        let mut parts = media.split(';').map(str::trim);
        let name = parts.next()?;
        parts
            .find_map(|parameter| {
                let (key, value) = parameter.split_once('=')?;
                key.trim()
                    .eq_ignore_ascii_case("version")
                    .then(|| value.trim().trim_matches('"').to_owned())
            })
            .or_else(|| {
                let (_, end) = name.split('+').next()?.rsplit_once(".v")?;
                (!end.is_empty() && end.bytes().all(|byte| byte.is_ascii_digit()))
                    .then(|| end.to_owned())
            })
    })
}

/// The values of the parameters when `path` fits `template`. They stay encoded.
fn matches<'a>(template: &str, path: &'a str) -> Option<Vec<&'a str>> {
    let mut values = Vec::new();
    let mut rest = Some(path.strip_prefix('/')?);
    for segment in template.strip_prefix('/')?.split('/') {
        let given = rest?;
        if segment.starts_with("{*") {
            values.push(given);
            return (!given.is_empty()).then_some(values);
        }
        let (part, after) = match given.split_once('/') {
            Some((part, after)) => (part, Some(after)),
            None => (given, None),
        };
        if segment.starts_with('{') && segment.ends_with('}') {
            if part.is_empty() {
                return None;
            }
            values.push(part);
        } else if segment != part {
            return None;
        }
        rest = after;
    }
    rest.is_none().then_some(values)
}

/// Writes the internal path of the chosen version in the request.
fn move_to(request: &mut Request, entry: &Entry) -> bool {
    let Some(values) = matches(&entry.public, request.uri().path()) else {
        return false;
    };
    let mut values = values.into_iter();
    let mut path = entry
        .internal
        .split('/')
        .map(|segment| {
            if segment.starts_with('{') && segment.ends_with('}') {
                values.next().unwrap_or_default()
            } else {
                segment
            }
        })
        .collect::<Vec<_>>()
        .join("/");
    if let Some(query) = request.uri().query() {
        path.push('?');
        path.push_str(query);
    }
    let mut parts = request.uri().clone().into_parts();
    let Ok(target) = PathAndQuery::try_from(path) else {
        return false;
    };
    parts.path_and_query = Some(target);
    match Uri::from_parts(parts) {
        Ok(uri) => {
            *request.uri_mut() = uri;
            true
        }
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_version_is_written_in_the_prefix() {
        assert_eq!(__versioned_prefix!("/orders", 2), "/v2/orders");
        assert_eq!(
            __versioned_prefix!("/api/{version}/orders", 12),
            "/api/v12/orders"
        );
        assert_eq!(__versioned_prefix!("/orders", 0), "/orders");
        assert_eq!(__versioned_prefix!("", 1), "/v1");
    }

    #[test]
    fn paths_fit_their_templates() {
        assert_eq!(
            matches("/orders/{id}", "/orders/a%2Fb"),
            Some(vec!["a%2Fb"])
        );
        assert_eq!(matches("/files/{*rest}", "/files/a/b"), Some(vec!["a/b"]));
        assert_eq!(matches("/orders", "/orders"), Some(vec![]));
        for path in ["/orders/", "/orders", "/orders/1/2", "orders/1"] {
            assert_eq!(matches("/orders/{id}", path), None, "{path}");
        }
    }

    #[test]
    fn versions_are_found_in_accept() {
        for (accept, version) in [
            ("application/json; version=2", Some("2")),
            ("text/html, application/json;Version=\"3\"", Some("3")),
            ("application/vnd.shop.v4+json", Some("4")),
            ("application/json;q=0.5", None),
            ("application/vnd.very+json", None),
        ] {
            assert_eq!(version_in_accept(accept).as_deref(), version, "{accept}");
        }
    }
}
