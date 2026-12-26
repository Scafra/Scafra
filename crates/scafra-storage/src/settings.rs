//! The section `storage` of the configuration.

use std::collections::BTreeMap;

use scafra::prelude::*;
use serde::{Deserialize, Serialize};

/// The section `storage` of the configuration: the first disk, and more by
/// name.
#[derive(Debug, Clone, Default, Serialize, Deserialize, Config)]
#[config(prefix = "storage")]
#[serde(default)]
pub struct StorageSettings {
    /// `file:<directory>`, `memory:`, `s3://<bucket>/<prefix>`,
    /// `az://<container>/<prefix>` or `gs://<bucket>/<prefix>`.
    pub url: Option<String>,
    /// Where a service with the API of S3, Azure or Google Cloud is, if it is not
    /// theirs.
    pub endpoint: Option<String>,
    /// The region, for S3.
    pub region: Option<String>,
    /// The name of the key, or of the Azure account. Without it, what the
    /// machine has is used, such as a role.
    pub access_key: Option<String>,
    /// The secret of the access key, or the key of a service account at Google
    /// as JSON.
    pub secret_key: Option<Secret>,
    /// Signs links to files that are not in a cloud. Every instance needs the
    /// same one. Without it, links work until the application stops.
    pub link_secret: Option<Secret>,
    /// More places, for `storage.disk("name")`.
    pub disks: BTreeMap<String, DiskSettings>,
}

/// One more place. It inherits nothing from `storage`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DiskSettings {
    /// Where the files are, such as `s3://pictures` or `file:data/pictures`.
    pub url: String,
    /// The address of a server that speaks like S3.
    pub endpoint: Option<String>,
    /// The region, for S3.
    pub region: Option<String>,
    /// The name of the access key.
    pub access_key: Option<String>,
    /// The secret of the access key.
    pub secret_key: Option<Secret>,
}
