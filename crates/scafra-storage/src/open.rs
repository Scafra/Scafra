//! Finds the place that an address names.

use std::{collections::BTreeMap, sync::Arc};

use object_store::{local::LocalFileSystem, memory::InMemory, path::Path, ObjectStore};
use scafra::{extension::Extension, prelude::*};
use scafra_security::tokens;
use url::Url;

use crate::{links::Links, Disk, DiskSettings, Sign, Storage, StorageError, StorageSettings};

/// The name of the place that `storage.url` names.
const DEFAULT: &str = "default";

/// Where files are in development, below the current directory.
const DEVELOPMENT: &str = ".scafra/storage";

fn wrong(text: impl Into<String>) -> StorageError {
    StorageError::Settings(text.into())
}

pub(crate) fn open(
    settings: &StorageSettings,
    clock: Clock,
    extension: &Extension,
) -> Result<Storage, StorageError> {
    let secret = match &settings.link_secret {
        Some(secret) if secret.expose().len() < 32 => {
            return Err(wrong("`storage.link_secret` needs at least 32 characters"));
        }
        Some(secret) => secret.expose().to_owned(),
        None => tokens::generate().map_err(|error| wrong(error.to_string()))?,
    };
    let links = Links::new(&secret, clock)?;
    if settings.disks.contains_key(DEFAULT) {
        return Err(wrong(
            "`storage.disks` cannot have a disk with the name `default`",
        ));
    }
    let test = extension.test_name();
    let disks = settings
        .disks
        .iter()
        .map(|(name, disk)| {
            let place = place(name, disk, &links, test.as_deref())?;
            Ok((name.clone(), alone(place)))
        })
        .collect::<Result<BTreeMap<_, _>, StorageError>>()?;
    let url = match &settings.url {
        Some(url) => url.clone(),
        None if extension.is_test() => "memory:".to_owned(),
        None if extension.is_production() => {
            return Err(wrong(
                "set `storage.url`, such as `s3://my-bucket` or `file:/var/lib/my-app`",
            ));
        }
        None => format!("file:{DEVELOPMENT}"),
    };
    let first = DiskSettings {
        url,
        endpoint: settings.endpoint.clone(),
        region: settings.region.clone(),
        access_key: settings.access_key.clone(),
        secret_key: settings.secret_key.clone(),
    };
    let first = place(DEFAULT, &first, &links, test.as_deref())?;
    Ok(Storage {
        disk: Arc::new(first),
        disks: Arc::new(disks),
    })
}

fn alone(disk: Disk) -> Storage {
    Storage {
        disk: Arc::new(disk),
        disks: Arc::default(),
    }
}

fn place(
    name: &str,
    settings: &DiskSettings,
    links: &Links,
    test: Option<&str>,
) -> Result<Disk, StorageError> {
    let key = if name == DEFAULT {
        "storage.url".to_owned()
    } else {
        format!("storage.disks.{name}.url")
    };
    let disk = |store: Arc<dyn ObjectStore>| Disk {
        name: name.to_owned(),
        store,
        signer: None,
        prefix: Path::default(),
        keeps_types: false,
        links: links.clone(),
    };
    if settings.url == "memory:" {
        return Ok(disk(Arc::new(InMemory::new())));
    }
    if let Some(directory) = settings.url.strip_prefix("file:") {
        // `file:///var/lib` and `file:/var/lib` are the same.
        let directory = directory
            .strip_prefix("//")
            .filter(|rest| rest.starts_with('/'))
            .unwrap_or(directory);
        if directory.is_empty() {
            return Err(wrong(format!("`{key}` needs a directory after `file:`")));
        }
        let failed = |error: String| wrong(format!("`{key}`: `{directory}`: {error}"));
        std::fs::create_dir_all(directory).map_err(|error| failed(error.to_string()))?;
        let store = LocalFileSystem::new_with_prefix(directory)
            .map_err(|error| failed(error.to_string()))?
            .with_automatic_cleanup(true);
        let mut disk = disk(Arc::new(store));
        disk.prefix = below("", test)?;
        return Ok(disk);
    }
    let url = Url::parse(&settings.url).map_err(|error| wrong(format!("`{key}`: {error}")))?;
    let bucket = url
        .host_str()
        .ok_or_else(|| wrong(format!("`{key}` needs the name of a bucket")))?;
    let prefix = below(url.path(), test)?;
    let cloud = cloud(url.scheme(), bucket, settings)
        .map_err(|reason| wrong(format!("`{key}`: {reason}")))?;
    let mut disk = disk(cloud.store);
    disk.signer = Some(cloud.signer);
    disk.prefix = prefix;
    disk.keeps_types = true;
    Ok(disk)
}

fn below(path: &str, test: Option<&str>) -> Result<Path, StorageError> {
    let path = Path::parse(path.trim_matches('/')).map_err(|error| wrong(error.to_string()))?;
    Ok(match test {
        Some(test) => path.join(test),
        None => path,
    })
}

struct Cloud {
    store: Arc<dyn ObjectStore>,
    signer: Sign,
}

#[cfg(feature = "gcs")]
use object_store::ClientOptions;

#[cfg(any(feature = "s3", feature = "azure", feature = "gcs"))]
impl Cloud {
    fn of(store: impl ObjectStore + object_store::signer::Signer) -> Self {
        let store = Arc::new(store);
        let signer = Arc::clone(&store);
        Self {
            store,
            signer: Arc::new(move |path, lasts| {
                let signer = Arc::clone(&signer);
                Box::pin(async move {
                    let method = scafra::web::axum::http::Method::GET;
                    let url = signer.signed_url(method, &path, lasts).await?;
                    Ok(url.into())
                })
            }),
        }
    }
}

#[allow(unused_variables)]
fn cloud(scheme: &str, bucket: &str, settings: &DiskSettings) -> Result<Cloud, String> {
    let secret = settings.secret_key.as_ref().map(Secret::expose);
    // The key of a service account at Google has its name inside.
    if scheme == "gs" && settings.access_key.is_some() {
        return Err(
            "write the whole key of the service account in `secret_key`, without `access_key`"
                .to_owned(),
        );
    }
    if scheme != "gs" && settings.access_key.is_some() != secret.is_some() {
        return Err("`access_key` and `secret_key` belong together".to_owned());
    }
    match scheme {
        #[cfg(feature = "s3")]
        "s3" => {
            let mut builder =
                object_store::aws::AmazonS3Builder::from_env().with_bucket_name(bucket);
            if let Some(region) = &settings.region {
                builder = builder.with_region(region);
            }
            if let Some(endpoint) = &settings.endpoint {
                builder = builder
                    .with_endpoint(endpoint)
                    .with_allow_http(endpoint.starts_with("http://"));
            }
            if let (Some(key), Some(secret)) = (&settings.access_key, secret) {
                builder = builder
                    .with_access_key_id(key)
                    .with_secret_access_key(secret);
            }
            let store = builder.build().map_err(|error| error.to_string())?;
            Ok(Cloud::of(store))
        }
        #[cfg(feature = "azure")]
        "az" => {
            let mut builder =
                object_store::azure::MicrosoftAzureBuilder::from_env().with_container_name(bucket);
            if let Some(endpoint) = &settings.endpoint {
                builder = builder
                    .with_endpoint(endpoint.clone())
                    .with_allow_http(endpoint.starts_with("http://"));
            }
            if let (Some(account), Some(key)) = (&settings.access_key, secret) {
                builder = builder.with_account(account).with_access_key(key);
            }
            let store = builder.build().map_err(|error| error.to_string())?;
            Ok(Cloud::of(store))
        }
        #[cfg(feature = "gcs")]
        "gs" => {
            let mut builder =
                object_store::gcp::GoogleCloudStorageBuilder::from_env().with_bucket_name(bucket);
            if let Some(endpoint) = &settings.endpoint {
                let is_plain = endpoint.starts_with("http://");
                builder = builder
                    .with_base_url(endpoint)
                    .with_client_options(ClientOptions::new().with_allow_http(is_plain));
            }
            if let Some(key) = secret {
                builder = builder.with_service_account_key(key);
            }
            let store = builder.build().map_err(|error| error.to_string())?;
            Ok(Cloud::of(store))
        }
        #[cfg(not(feature = "s3"))]
        "s3" => Err("select the feature `s3` of `scafra-storage`".to_owned()),
        #[cfg(not(feature = "azure"))]
        "az" => Err("select the feature `azure` of `scafra-storage`".to_owned()),
        #[cfg(not(feature = "gcs"))]
        "gs" => Err("select the feature `gcs` of `scafra-storage`".to_owned()),
        other => Err(format!(
            "`{other}:` is not known; write `file:`, `s3://`, `az://` or `gs://`"
        )),
    }
}
