//! Publishes the generated API description.

use axum::{
    http::header,
    response::{Html, IntoResponse},
    routing::get,
    Router,
};
use scafra_openapi::{document, DocumentInfo, DocumentedRoute, DOCS_PAGE};

use serde_json::json;
use std::collections::BTreeSet;

use crate::{join_paths, RouteMetadata, VersionStrategy, Versioning, WebError};

/// Where the API description is published.
#[derive(Debug, Clone)]
pub struct Documentation {
    /// Where the document is.
    pub path: String,
    /// Where people read it.
    pub docs_path: String,
    /// Name and version of the API.
    pub info: DocumentInfo,
}

/// Describes every route without starting a server. When clients write the
/// version outside the path, the newest version of each route is described.
pub fn describe_routes(
    info: &DocumentInfo,
    routes: &[RouteMetadata],
    versioning: &Versioning,
) -> serde_json::Value {
    describe(info, routes, versioning, false)
}

/// Has what every version can answer, for tests that compare answers with it.
#[doc(hidden)]
pub fn describe_versions(
    info: &DocumentInfo,
    routes: &[RouteMetadata],
    versioning: &Versioning,
) -> serde_json::Value {
    describe(info, routes, versioning, true)
}

fn describe(
    info: &DocumentInfo,
    routes: &[RouteMetadata],
    versioning: &Versioning,
    all_versions: bool,
) -> serde_json::Value {
    let protected = crate::routing::protected_routes(routes);
    let in_path = versioning.strategy == VersionStrategy::Path;
    let entries = routes
        .iter()
        .map(crate::versioning::entry)
        .collect::<Vec<_>>();
    let routes = routes
        .iter()
        .zip(protected)
        .zip(&entries)
        .filter_map(|((route, protected), entry)| {
            let mut documented = DocumentedRoute {
                controller: route.controller,
                method: route.method,
                prefix: route.prefix,
                path: route.path,
                full_path: join_paths(route.prefix, route.path),
                protected,
                access: crate::routing::access_of(route),
                deprecated: false,
                version_parameter: None,
            };
            let Some(entry) = entry else {
                return Some(documented);
            };
            documented.deprecated = versioning
                .deprecated
                .iter()
                .any(|deprecated| deprecated.version == entry.version);
            if in_path {
                return Some(documented);
            }
            let versions = routes
                .iter()
                .zip(&entries)
                .filter_map(|(other, entry)| Some((other, entry.as_ref()?)))
                .filter(|(other, other_entry)| {
                    other.method == route.method && other_entry.public == entry.public
                })
                .map(|(_, entry)| entry.version)
                .collect::<BTreeSet<_>>();
            if !all_versions && versions.last() != Some(&entry.version) {
                return None;
            }
            documented.full_path.clone_from(&entry.public);
            documented.version_parameter = version_parameter(versioning, &versions);
            Some(documented)
        })
        .collect::<Vec<_>>();
    document(info, &routes)
}

fn version_parameter(
    versioning: &Versioning,
    versions: &BTreeSet<u32>,
) -> Option<serde_json::Value> {
    let (place, name) = match &versioning.strategy {
        VersionStrategy::Path | VersionStrategy::MediaType => return None,
        VersionStrategy::Header(name) => ("header", name.as_str()),
        VersionStrategy::Query(name) => ("query", name.as_str()),
    };
    let mut schema = json!({"type": "integer", "enum": versions});
    if let Some(default) = versioning.default {
        schema["default"] = json!(default);
    }
    Some(json!({
        "name": name,
        "in": place,
        "required": versioning.default.is_none(),
        "description": "The version of the API.",
        "schema": schema,
    }))
}

pub(crate) fn router(
    documentation: &Documentation,
    routes: &[RouteMetadata],
    versioning: &Versioning,
) -> Result<Router, WebError> {
    for path in [&documentation.path, &documentation.docs_path] {
        if let Some(route) = routes
            .iter()
            .find(|route| route.method == "GET" && join_paths(route.prefix, route.path) == **path)
        {
            return Err(WebError::DuplicateRoute {
                method: "GET".to_owned(),
                path: path.clone(),
                first: "scafra-openapi",
                second: route.controller,
            });
        }
    }
    let description = describe_routes(&documentation.info, routes, versioning).to_string();
    // The path was checked with the rest of the configuration, but it still
    // ends up in a script.
    let path = serde_json::Value::String(documentation.path.clone())
        .to_string()
        .replace('<', "\\u003c");
    let page = DOCS_PAGE.replace("\"__SCAFRA_OPENAPI_PATH__\"", &path);
    Ok(Router::new()
        .route(
            &documentation.path,
            get(move || {
                let description = description.clone();
                async move {
                    ([(header::CONTENT_TYPE, "application/json")], description).into_response()
                }
            }),
        )
        .route(
            &documentation.docs_path,
            get(move || {
                let page = page.clone();
                async move { Html(page) }
            }),
        ))
}
