//! The options of a route, on the methods of a controller.

use scafra::prelude::*;

#[controller("/desk")]
pub struct Desk;

#[routes]
impl Desk {
    #[post("/bell")]
    #[public]
    #[limits(rate = "2/1h")]
    async fn ring(&self) -> &'static str {
        "ding"
    }

    #[post("/orders")]
    #[public]
    #[idempotent]
    async fn order(&self) -> &'static str {
        "ordered"
    }

    #[get("/sign")]
    #[public]
    #[etag]
    async fn sign(&self) -> &'static str {
        "open"
    }

    #[post("/notes")]
    #[public]
    #[limits(rate = "5/1h", body = "1KB", timeout = "5s")]
    #[idempotent]
    async fn note(&self) -> &'static str {
        "noted"
    }
}

#[cfg(test)]
mod tests {
    use scafra::test::TestApp;

    #[scafra::test]
    async fn options_work_on_the_methods_of_a_controller(app: TestApp) {
        for status in [200, 200, 429] {
            app.post("/desk/bell").await.assert_status(status);
        }
        for replayed in [None, Some("true")] {
            for path in ["/desk/orders", "/desk/notes"] {
                let answer = app.post(path).header("Idempotency-Key", path).await;
                assert_eq!(answer.status, 200);
                assert_eq!(answer.header("idempotency-replayed"), replayed);
            }
        }
        let first = app.get("/desk/sign").await.assert_status(200);
        let tag = first.header("etag").unwrap();
        let again = app.get("/desk/sign").header("If-None-Match", tag).await;
        assert_eq!(again.status, 304);
    }
}
