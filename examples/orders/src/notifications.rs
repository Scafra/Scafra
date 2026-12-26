use scafra::prelude::*;
use serde::{Deserialize, Serialize};

/// Tells a customer about an order.
pub trait Notifier: Send + Sync {
    fn order_placed(&self, customer: &str, id: i64);
}

#[derive(Debug, Default, Serialize, Deserialize, Config)]
#[config(prefix = "notifications")]
pub struct NotificationSettings {
    #[config(required)]
    pub sender: String,
}

#[service]
pub struct LogNotifier {
    settings: Settings<NotificationSettings>,
}

impl Notifier for LogNotifier {
    fn order_placed(&self, _customer: &str, id: i64) {
        info!(order = id, sender = %self.settings.sender, "order confirmation sent");
    }
}

#[on_start]
pub async fn announce(settings: Settings<NotificationSettings>) {
    info!(sender = %settings.sender, "notifications are ready");
}
