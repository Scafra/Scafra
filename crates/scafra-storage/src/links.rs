//! Links to files that no cloud can sign.

use std::time::Duration;

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use hmac::{Hmac, KeyInit, Mac};
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use scafra::{
    prelude::*,
    web::axum::{
        http::{header, HeaderValue},
        response::{IntoResponse, Response},
    },
};
use serde::Deserialize;
use sha2::Sha256;

use crate::{Storage, StorageError};

const KEPT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'/')
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

#[derive(Clone)]
pub(crate) struct Links {
    key: Hmac<Sha256>,
    clock: Clock,
}

impl Links {
    pub(crate) fn new(secret: &str, clock: Clock) -> Result<Self, StorageError> {
        let key = Hmac::new_from_slice(secret.as_bytes())
            .map_err(|error| StorageError::Settings(error.to_string()))?;
        Ok(Self { key, clock })
    }

    fn signed(&self, disk: &str, path: &str, expires: i64) -> Hmac<Sha256> {
        let mut key = self.key.clone();
        // No name of a disk or a path has a line break.
        key.update(format!("{disk}\n{path}\n{expires}").as_bytes());
        key
    }

    pub(crate) fn make(&self, disk: &str, path: &str, lasts: Duration) -> String {
        let lasts = i64::try_from(lasts.as_secs()).unwrap_or(i64::MAX);
        let expires = (self.clock.unix_millis() / 1000).saturating_add(lasts);
        let signature = self.signed(disk, path, expires).finalize().into_bytes();
        format!(
            "/storage/{}/{}?expires={expires}&signature={}",
            utf8_percent_encode(disk, KEPT),
            utf8_percent_encode(path, KEPT),
            URL_SAFE_NO_PAD.encode(signature),
        )
    }

    fn is_valid(&self, disk: &str, path: &str, link: &Link) -> bool {
        let Ok(signature) = URL_SAFE_NO_PAD.decode(&link.signature) else {
            return false;
        };
        // The comparison takes the same time for every wrong signature.
        self.signed(disk, path, link.expires)
            .verify_slice(&signature)
            .is_ok()
            && self.clock.unix_millis() / 1000 < link.expires
    }
}

/// What a signed link carries.
#[derive(Debug, Deserialize)]
pub struct Link {
    expires: i64,
    signature: String,
}

/// Answers the links of [`Storage::link`].
#[controller("/storage", public)]
pub struct StorageLinks {
    storage: Storage,
}

#[routes]
impl StorageLinks {
    /// The signature is the permission. Every other request is answered as if
    /// there was nothing here.
    #[get("/{disk}/{*path}")]
    async fn open(
        &self,
        Path((disk, path)): Path<(String, String)>,
        Query(link): Query<Link>,
    ) -> Result<Response> {
        let storage = self.storage.disk_named(&disk).ok_or(AppError::NotFound)?;
        if !storage.links().is_valid(&disk, &path, &link) {
            return Err(AppError::NotFound);
        }
        let mut response = storage.download(&path).await?.into_response();
        // Not longer than the link works, and in no shared cache.
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, no-store"),
        );
        Ok(response)
    }
}
