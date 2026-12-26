use scafra::prelude::*;
use scafra_redis::{redis::AsyncCommands, Redis, RedisError};

#[service]
pub struct Visits {
    redis: Redis,
}

impl Visits {
    async fn count(&self, page: &str) -> Result<u64, RedisError> {
        Ok(self.redis.connection().incr(page, 1).await?)
    }
}

#[post("/visits/{page}")]
#[public]
async fn visit(visits: Arc<Visits>, Path(page): Path<String>) -> Result<Json<u64>> {
    Ok(Json(visits.count(&page).await?))
}

#[cfg(test)]
mod tests {
    use scafra::test::TestApp;

    /// Both run in the same container.
    #[scafra::test]
    async fn a_test_does_not_see_the_keys_of_another(app: TestApp) {
        for expected in 1..=2 {
            assert_eq!(app.post("/visits/start").await.json::<u64>(), expected);
        }
    }

    #[scafra::test]
    async fn the_other_test(app: TestApp) {
        for expected in 1..=9 {
            assert_eq!(app.post("/visits/start").await.json::<u64>(), expected);
        }
    }

    #[scafra::test]
    async fn readiness_asks_redis(app: TestApp) {
        app.get("/ready").await.assert_status(200);
    }

    #[scafra::test(config("actuator.health.checks" = "[redis]"))]
    async fn the_check_has_the_name_of_the_service(app: TestApp) {
        app.get("/ready").await.assert_status(200);
    }
}
