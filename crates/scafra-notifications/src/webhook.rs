//! Calls to addresses of others, signed as Standard Webhooks says.

use base64::{engine::general_purpose::STANDARD, Engine as _};
use hmac::{Hmac, KeyInit, Mac};
use scafra::{jobs::QueuedJob, prelude::*, web::axum::http::Method};
use scafra_client::PublicWeb;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::Sha256;

use crate::{Notification, NotificationError};

const SHORTEST_KEY: usize = 24;

/// A call that waits.
#[derive(Clone, Serialize, Deserialize)]
pub struct Webhook {
    url: String,
    /// Only the bytes of the key, as base64.
    key: String,
    id: String,
    body: String,
}

impl std::fmt::Debug for Webhook {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Webhook")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl QueuedJob for Webhook {
    const NAME: &'static str = "scafra_notification_webhook";
}

/// The value of `webhook-signature`. `time` is in seconds.
pub fn sign(key: &[u8], id: &str, time: i64, body: &str) -> Result<String, NotificationError> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).map_err(|_| NotificationError::Secret)?;
    mac.update(format!("{id}.{time}.{body}").as_bytes());
    Ok(format!(
        "v1,{}",
        STANDARD.encode(mac.finalize().into_bytes())
    ))
}

fn key(secret: &Secret) -> Result<Vec<u8>, NotificationError> {
    let secret = secret.expose();
    let key = match secret.strip_prefix("whsec_") {
        Some(encoded) => STANDARD.decode(encoded).unwrap_or_default(),
        None => secret.as_bytes().to_vec(),
    };
    if key.len() < SHORTEST_KEY {
        return Err(NotificationError::Secret);
    }
    Ok(key)
}

impl Webhook {
    pub(crate) fn new<N: Notification>(
        url: &str,
        secret: &Secret,
        id: &str,
        time: i64,
        data: &serde_json::Value,
    ) -> Result<Self, NotificationError> {
        let body = json!({ "type": N::NAME, "timestamp": time, "data": data });
        Ok(Self {
            url: url.to_owned(),
            key: STANDARD.encode(key(secret)?),
            id: id.to_owned(),
            body: body.to_string(),
        })
    }

    /// The signature is new for each attempt, because receivers refuse old
    /// ones. The id stays, so they can see that they have had it.
    pub(crate) async fn call(
        &self,
        web: &PublicWeb,
        time: i64,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let key = STANDARD.decode(&self.key)?;
        let signature = sign(&key, &self.id, time, &self.body)?;
        web.request(Method::POST, &self.url)?
            .header("webhook-id", &self.id)?
            .header("webhook-timestamp", &time.to_string())?
            .header("webhook-signature", &signature)?
            .body("application/json", self.body.clone())?
            .send()
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The example of the specification.
    #[test]
    fn signatures_are_those_of_the_standard() {
        let secret = Secret::new("whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw".to_owned());
        let signature = sign(
            &key(&secret).unwrap(),
            "msg_p5jXN8AQM9LWM0D4loKWxJek",
            1_614_265_330,
            r#"{"test": 2432232314}"#,
        );
        assert_eq!(
            signature.unwrap(),
            "v1,g0hM9SsE+OTPJTGt/tmIKtSyZlE3uFJELVlNIOLJ1OE="
        );
        assert!(key(&Secret::new("short".to_owned())).is_err());
        assert!(key(&Secret::new("whsec_c2hvcnQ=".to_owned())).is_err());
    }
}
