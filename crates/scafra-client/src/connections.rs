//! The connections of a client, with the certificates of the moment.

use std::{
    path::Path,
    sync::{Arc, PoisonError, RwLock},
    time::{Duration, Instant},
};

use crate::{
    addresses::{PublicNames, Rules},
    ClientSettings,
};

/// Makes new connections when a certificate has been renewed. Without files
/// there is nothing to look at, and a call only copies a pointer.
pub(crate) struct Connections {
    settings: ClientSettings,
    rules: Rules,
    current: RwLock<Current>,
}

struct Current {
    client: reqwest::Client,
    files: Files,
    looked: Instant,
}

#[derive(Default, PartialEq, Eq)]
struct Files {
    authority: Option<Vec<u8>>,
    identity: Option<Vec<u8>>,
}

impl Connections {
    pub(crate) fn new(settings: &ClientSettings, rules: &Rules) -> Result<Self, String> {
        let files = Files::read(settings)?;
        let client = connect(settings, rules, &files)?;
        Ok(Self {
            settings: settings.clone(),
            rules: rules.clone(),
            current: RwLock::new(Current {
                client,
                files,
                looked: Instant::now(),
            }),
        })
    }

    /// The connections for a call that begins now.
    pub(crate) async fn now(self: &Arc<Self>) -> reqwest::Client {
        let every = Duration::from_secs(self.settings.certificate_reload_seconds.max(1));
        let (client, is_old) = {
            let current = self.current.read().unwrap_or_else(PoisonError::into_inner);
            let has_files = current.files != Files::default();
            let is_old = has_files && current.looked.elapsed() >= every;
            (current.client.clone(), is_old)
        };
        if !is_old || !self.is_first(every) {
            return client;
        }
        let connections = Arc::clone(self);
        match tokio::task::spawn_blocking(move || connections.refresh()).await {
            Ok(Ok(Some(new))) => {
                tracing::info!("a new certificate is used for calls");
                new
            }
            Ok(Err(error)) => {
                // The files may be written at this moment.
                tracing::warn!(%error, "the old certificate is still used for calls");
                client
            }
            _ => client,
        }
    }

    /// One call looks at the files, and the others go on.
    fn is_first(&self, every: Duration) -> bool {
        let mut current = self.current.write().unwrap_or_else(PoisonError::into_inner);
        let is_first = current.looked.elapsed() >= every;
        if is_first {
            current.looked = Instant::now();
        }
        is_first
    }

    fn refresh(&self) -> Result<Option<reqwest::Client>, String> {
        let files = Files::read(&self.settings)?;
        let is_same = {
            let current = self.current.read().unwrap_or_else(PoisonError::into_inner);
            current.files == files
        };
        if is_same {
            return Ok(None);
        }
        let client = connect(&self.settings, &self.rules, &files)?;
        let mut current = self.current.write().unwrap_or_else(PoisonError::into_inner);
        current.client = client.clone();
        current.files = files;
        Ok(Some(client))
    }
}

impl Files {
    fn read(settings: &ClientSettings) -> Result<Self, String> {
        let read = |path: &Path, key: &str| {
            std::fs::read(path).map_err(|error| format!("`{key}` cannot be read: {error}"))
        };
        let authority = settings.ca_file.as_deref();
        let identity = settings.identity_file.as_deref();
        Ok(Self {
            authority: authority.map(|path| read(path, "ca_file")).transpose()?,
            identity: identity
                .map(|path| read(path, "identity_file"))
                .transpose()?,
        })
    }
}

fn connect(
    settings: &ClientSettings,
    rules: &Rules,
    files: &Files,
) -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder()
        .connect_timeout(Duration::from_millis(settings.connect_timeout_ms))
        .timeout(Duration::from_millis(settings.timeout_ms))
        .redirect(rules.redirects())
        .referer(false)
        .user_agent("scafra");
    if rules.public_only {
        // A proxy would look the name up itself, where nobody checks it.
        builder = builder.no_proxy().dns_resolver(Arc::new(PublicNames));
    }
    if let Some(text) = &files.authority {
        let authorities = reqwest::Certificate::from_pem_bundle(text)
            .ok()
            .filter(|authorities| !authorities.is_empty())
            .ok_or("`ca_file` is not a certificate in PEM")?;
        for authority in authorities {
            builder = builder.add_root_certificate(authority);
        }
    }
    if let Some(text) = &files.identity {
        let identity = reqwest::Identity::from_pem(text)
            .map_err(|_| "`identity_file` needs a certificate and its key in PEM".to_owned())?;
        builder = builder.identity(identity);
    }
    builder
        .build()
        .map_err(|error| format!("the client cannot be made: {error}"))
}
