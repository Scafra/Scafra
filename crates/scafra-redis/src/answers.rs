//! The answers of `#[idempotent]`, for several instances together.

use std::{future::Future, pin::Pin, sync::LazyLock, time::Duration};

use redis::{AsyncCommands, Script};
use scafra::{
    extension::Extension,
    prelude::*,
    web::{IdempotencyStore, KeptAnswer, Known},
};

use crate::Redis;

type Answer<'a, T> =
    Pin<Box<dyn Future<Output = Result<T, Box<dyn std::error::Error + Send + Sync>>> + Send + 'a>>;

/// Reads the key, or takes it. The value is the hash of the request, a space
/// and the answer, which is missing while the call runs.
static BEGIN: LazyLock<Script> = LazyLock::new(|| {
    Script::new(
        "local known = redis.call('GET', KEYS[1])
         if not known then
             redis.call('SET', KEYS[1], ARGV[1] .. ' ', 'PX', ARGV[2])
         end
         return known",
    )
});

/// Keeps answers in Redis. The application uses it when `redis.idempotency` is
/// `true`.
#[derive(Debug, Clone)]
pub struct SharedAnswers {
    redis: Redis,
    prefix: String,
}

impl IdempotencyStore for SharedAnswers {
    fn begin<'a>(&'a self, key: &'a str, request: &'a str, at_most: Duration) -> Answer<'a, Known> {
        Box::pin(async move {
            let known: Option<Vec<u8>> = BEGIN
                .key(format!("{}{key}", self.prefix))
                .arg(request)
                .arg(u64::try_from(at_most.as_millis())?)
                .invoke_async(&mut self.redis.connection())
                .await?;
            let Some(known) = known else {
                return Ok(Known::New);
            };
            let mut parts = known.splitn(2, |byte| *byte == b' ');
            let (of, answer) = (parts.next().unwrap_or_default(), parts.next());
            Ok(match answer {
                _ if of != request.as_bytes() => Known::Other,
                Some(answer) if !answer.is_empty() => Known::Done(serde_json::from_slice(answer)?),
                _ => Known::Running,
            })
        })
    }

    fn finish<'a>(
        &'a self,
        key: &'a str,
        request: &'a str,
        answer: KeptAnswer,
        keep: Duration,
    ) -> Answer<'a, ()> {
        Box::pin(async move {
            let value = format!("{request} {}", serde_json::to_string(&answer)?);
            let milliseconds = u64::try_from(keep.as_millis())?.max(1);
            self.redis
                .connection()
                .pset_ex::<_, _, ()>(format!("{}{key}", self.prefix), value, milliseconds)
                .await?;
            Ok(())
        })
    }

    fn forget<'a>(&'a self, key: &'a str) -> Answer<'a, ()> {
        Box::pin(async move {
            self.redis
                .connection()
                .del::<_, ()>(format!("{}{key}", self.prefix))
                .await?;
            Ok(())
        })
    }
}

/// Shares the answers of `#[idempotent]` when `redis.idempotency` is true.
#[provides(keep, when = "redis.idempotency")]
pub fn shared_answers(redis: Redis, extension: Extension) -> SharedAnswers {
    let answers = SharedAnswers {
        redis,
        prefix: format!("{}:answer:", extension.application()),
    };
    extension.share::<Arc<dyn IdempotencyStore>>(Arc::new(answers.clone()));
    answers
}
