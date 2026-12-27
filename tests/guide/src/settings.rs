use scafra::prelude::*;
use serde::{Deserialize, Serialize};

// [mail-settings]
#[derive(Debug, Default, Serialize, Deserialize, Config)]
#[config(prefix = "post")]
pub struct PostSettings {
    #[config(required)]
    pub sender: String,
    pub password: Secret,
}
// [/mail-settings]

// [live-settings]
#[derive(Debug, Default, Clone, Serialize, Deserialize, Config)]
#[config(prefix = "queue")]
pub struct QueueSettings {
    /// How many people work at the desk.
    #[validate(range(min = 1, max = 50))]
    pub desks: u32,
}

#[service]
pub struct WaitingTime {
    settings: LiveSettings<QueueSettings>,
}

impl WaitingTime {
    pub fn minutes(&self, people: u32) -> u32 {
        people * 5 / self.settings.now().desks
    }
}
// [/live-settings]

#[scafra::test]
async fn the_time_follows_the_settings(waiting: std::sync::Arc<WaitingTime>) {
    assert_eq!(waiting.minutes(12), 30);
}
