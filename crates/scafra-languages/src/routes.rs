//! Finds the language of a request.

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use scafra::{
    extension::Extension,
    foundation::{problem::Translate, ProblemDetails},
    prelude::*,
    web::axum::{
        extract::{FromRequestParts, Request},
        http::{header, request::Parts, HeaderMap, HeaderValue},
        middleware::{from_fn, Next},
        response::Response,
    },
};
use serde::{Deserialize, Serialize};

use crate::{errors, Languages, Words};

/// Who reads the answer to the running request.
#[derive(Clone)]
struct Reader {
    words: Words,
    /// Whether the answer depends on the language.
    is_asked: Arc<AtomicBool>,
}

impl Reader {
    fn words(&self) -> &Words {
        self.is_asked.store(true, Ordering::Relaxed);
        &self.words
    }
}

tokio::task_local! {
    static READER: Reader;
}

/// The section `languages` of the configuration.
#[derive(Debug, Clone, Default, Serialize, Deserialize, Config)]
#[config(prefix = "languages")]
#[serde(default)]
pub struct LanguageSettings {
    /// A cookie with the language that a user has chosen. It is used before
    /// what the browser says.
    pub cookie: Option<String>,
}

/// The languages, ready for requests. Applications use [`Languages`].
#[derive(Debug)]
pub struct SpokenLanguages;

/// Reads the language of every request, and translates the errors in answers.
#[provides(keep)]
pub fn languages(
    languages: Arc<Languages>,
    settings: Settings<LanguageSettings>,
    extension: Extension,
) -> SpokenLanguages {
    extension.share(Translate(Arc::new(|fields| {
        let _ = READER.try_with(|reader| {
            if !fields.is_empty() {
                errors::translate_fields(fields, reader.words());
            }
        });
    })));
    let cookie = settings.cookie.clone();
    extension.around_routes(move |router| {
        let (languages, cookie) = (Languages::clone(&languages), cookie.clone());
        router.layer(from_fn(move |request: Request, next: Next| {
            let words = read(&languages, cookie.as_deref(), request.headers());
            answer(words, cookie.is_some(), request, next)
        }))
    });
    SpokenLanguages
}

fn read(languages: &Languages, cookie: Option<&str>, headers: &HeaderMap) -> Words {
    let chosen = cookie.and_then(|name| {
        let cookies = headers.get_all(header::COOKIE).iter();
        cookies
            .filter_map(|line| line.to_str().ok())
            .flat_map(|line| line.split(';'))
            .filter_map(|cookie| cookie.trim().split_once('='))
            .find(|(other, _)| *other == name)
            .and_then(|(_, value)| languages.find(value))
    });
    chosen.unwrap_or_else(|| {
        let accept = headers.get(header::ACCEPT_LANGUAGE);
        languages.accepted(
            accept
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default(),
        )
    })
}

async fn answer(words: Words, has_cookie: bool, mut request: Request, next: Next) -> Response {
    let reader = Reader {
        words,
        is_asked: Arc::default(),
    };
    request.extensions_mut().insert(reader.clone());
    let mut response = READER.scope(reader.clone(), next.run(request)).await;
    if let Some(problem) = response.extensions_mut().get_mut::<ProblemDetails>() {
        errors::translate(problem, reader.words());
    }
    if !reader.is_asked.load(Ordering::Relaxed) {
        return response;
    }
    let headers = response.headers_mut();
    // A cache on the way must not give the answer to a reader of another
    // language.
    headers.append(header::VARY, HeaderValue::from_static("accept-language"));
    if has_cookie {
        headers.append(header::VARY, HeaderValue::from_static("cookie"));
    }
    if !headers.contains_key(header::CONTENT_LANGUAGE) {
        if let Ok(language) = HeaderValue::from_str(reader.words.language()) {
            headers.insert(header::CONTENT_LANGUAGE, language);
        }
    }
    response
}

impl Words {
    /// The words of the reader of the running request, where they cannot be an
    /// argument. `None` outside a request.
    pub fn current() -> Option<Self> {
        READER.try_with(|reader| reader.words().clone()).ok()
    }
}

/// The application has no [`Languages`], which the build should have said.
#[derive(Debug, thiserror::Error)]
#[error("provide `Languages` with `#[provides]`")]
struct NoLanguages;

impl<S: Send + Sync> FromRequestParts<S> for Words {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, AppError> {
        let reader = parts.extensions.get::<Reader>();
        let words = reader.map(|reader| reader.words().clone());
        words.ok_or_else(|| AppError::internal(NoLanguages))
    }
}
