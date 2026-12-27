//! Sessions and limits that every instance shares.

use std::time::Duration;

use scafra::prelude::*;
use scafra_redis::{redis::AsyncCommands, Redis};
use scafra_session::{Session, Sessions};

#[post("/login/{name}")]
#[public]
#[limits(rate = "3/1m")]
async fn login(session: Session, Path(name): Path<String>) -> Result<StatusCode> {
    session.login(CurrentUser::new(name))?;
    Ok(StatusCode::NO_CONTENT)
}

#[post("/logout")]
async fn logout(session: Session) -> StatusCode {
    session.logout();
    StatusCode::NO_CONTENT
}

#[post("/others")]
async fn end_others(session: Session, sessions: Sessions) -> Result<String> {
    Ok(sessions.end_others(&session).await?.to_string())
}

#[get("/me")]
async fn me(user: CurrentUser) -> String {
    user.name().unwrap_or_default().to_owned()
}

/// The names in Redis, without what is secret.
#[get("/keys")]
#[public]
async fn keys(redis: Redis) -> Result<Json<Vec<String>>> {
    let mut redis = redis.connection();
    let mut keys: Vec<String> = redis.keys("*").await.map_err(AppError::internal)?;
    for key in &mut keys {
        let left: i64 = redis.pttl(&*key).await.map_err(AppError::internal)?;
        let ends =
            left > 0 && Duration::from_millis(left.unsigned_abs()) < Duration::from_secs(3600);
        let end = key.rfind(':').unwrap_or(key.len());
        key.truncate(end);
        key.push_str(if ends { " ends" } else { " stays" });
    }
    keys.sort();
    Ok(Json(keys))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use scafra::test::TestApp;

    #[scafra::test]
    async fn sessions_are_in_redis(app: TestApp) {
        let (phone, laptop) = (app.browser(), app.browser());
        for browser in [&phone, &laptop] {
            browser.post("/login/ada").await.assert_status(204);
            assert_eq!(browser.get("/me").await.text(), "ada");
        }
        let keys = app.get("/keys").await.json::<Vec<String>>();
        let expected = [
            "extensions:rate:POST /login/{name}|ip ends",
            "extensions:session ends",
            "extensions:session ends",
            "extensions:sessions-of ends",
        ];
        assert_eq!(keys, expected);
        assert_eq!(phone.post("/others").await.text(), "1");
        laptop
            .get("/me")
            .header("accept", "*/*")
            .await
            .assert_status(401);
        phone.post("/logout").await.assert_status(204);
        phone.get("/me").await.assert_status(401);
    }

    #[scafra::test]
    async fn limits_are_counted_in_redis(app: TestApp) {
        for _ in 0..3 {
            app.post("/login/ada").await.assert_status(204);
        }
        let refused = app.post("/login/ada").await.assert_status(429);
        assert_eq!(refused.header("retry-after"), Some("20"));
        app.advance(Duration::from_secs(20)).await;
        app.post("/login/ada").await.assert_status(204);
        app.post("/login/ada").await.assert_status(429);
    }
}
