//! Limits that several instances count together.

use std::{future::Future, pin::Pin, sync::LazyLock, time::Duration};

use redis::Script;
use scafra::{
    extension::Extension,
    prelude::*,
    web::{RateCall, RateStore},
};

use crate::Redis;

/// The same rule as [`RateCall::decide`], in one step for every instance.
/// The clock is that of the server, so the instances do not have to agree.
static TAKE: LazyLock<Script> = LazyLock::new(|| {
    Script::new(
        "local requests, period, now = tonumber(ARGV[1]), tonumber(ARGV[2]), tonumber(ARGV[3])
         if now < 0 then
             local time = redis.call('TIME')
             now = time[1] * 1000 + math.floor(time[2] / 1000)
         end
         local step = math.max(math.floor(period / requests), 1)
         local state = tonumber(redis.call('GET', KEYS[1]) or now)
         local next = math.max(state, now) + step
         local wait = next - period - now
         if wait > 0 then
             return wait
         end
         redis.call('SET', KEYS[1], string.format('%.0f', next), 'PX', math.max(next - now, 1))
         return 0",
    )
});

/// Counts calls in Redis. The application uses it when `redis.rate_limits` is
/// `true`.
#[derive(Debug, Clone)]
pub struct SharedRates {
    redis: Redis,
    prefix: String,
    /// The clock of a test stands still.
    own_clock: bool,
}

impl RateStore for SharedRates {
    fn take<'a>(
        &'a self,
        call: RateCall<'a>,
    ) -> Pin<
        Box<
            dyn Future<Output = Result<Duration, Box<dyn std::error::Error + Send + Sync>>>
                + Send
                + 'a,
        >,
    > {
        Box::pin(async move {
            let wait: u64 = TAKE
                .key(format!("{}{}", self.prefix, call.key))
                .arg(call.requests)
                .arg(u64::try_from(call.per.as_millis())?)
                .arg(if self.own_clock { call.now } else { -1 })
                .invoke_async(&mut self.redis.connection())
                .await?;
            Ok(Duration::from_millis(wait))
        })
    }
}

/// Shares the numbers of `#[limits(rate = ...)]` when `redis.rate_limits` is
/// true.
#[provides(keep, when = "redis.rate_limits")]
pub fn shared_rates(redis: Redis, extension: Extension) -> SharedRates {
    let rates = SharedRates {
        redis,
        prefix: format!("{}:rate:", extension.application()),
        own_clock: extension.is_test(),
    };
    extension.share::<Arc<dyn RateStore>>(Arc::new(rates.clone()));
    rates
}
