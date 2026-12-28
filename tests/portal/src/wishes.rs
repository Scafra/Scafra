//! Rows that belong to one of the companies that share the shop.

use scafra::prelude::*;
use scafra_cache::cached;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, Entity)]
#[entity(table = "wishes")]
pub struct Wish {
    #[id]
    pub id: i64,
    /// Never from the client.
    #[tenant]
    #[serde(skip)]
    pub company: String,
    pub text: String,
}

#[repository]
pub trait Wishes: Crud<Wish, i64> {}

#[get("/wishes")]
#[authenticated]
async fn list(wishes: Arc<dyn Wishes>, Query(page): Query<Page>) -> Result<Json<Slice<Wish>>> {
    Ok(Json(wishes.list(page).await?))
}

#[get("/wishes/{id}")]
#[authenticated]
async fn find(wishes: Arc<dyn Wishes>, Path(id): Path<i64>) -> Result<Json<Wish>> {
    Ok(Json(wishes.get(&id).await?))
}

/// How many wishes there are, which is remembered.
#[service]
pub struct Counts {
    wishes: Arc<dyn Wishes>,
}

impl Counts {
    #[cached("wishes", key = "all")]
    pub async fn all(&self) -> Result<i64, DataError> {
        self.wishes.count().await
    }
}

#[get("/wishes/count")]
#[authenticated]
async fn count(counts: Arc<Counts>) -> Result<Json<i64>> {
    Ok(Json(counts.all().await?))
}

#[post("/wishes")]
#[authenticated]
#[idempotent]
async fn add(wishes: Arc<dyn Wishes>, Json(wish): Json<Wish>) -> Result<Created<Wish>> {
    Ok(Created::new(wishes.insert(wish).await?))
}

#[cfg(test)]
mod tests {
    use scafra::test::TestApp;
    use serde_json::json;

    use super::*;

    #[scafra::test]
    async fn a_company_only_sees_its_own_wishes(app: TestApp) {
        let north = app.as_user("ada").with_tenant("north");
        let south = app.as_user("bob").with_tenant("south");
        let wish = json!({ "id": 0, "text": "a bike", "company": "south" });
        let added = north.post("/wishes").json(&wish).await.assert_status(201);
        let address = format!("/wishes/{}", added.json::<Wish>().id);
        north.get(&address).await.assert_status(200);
        south.get(&address).await.assert_status(404);
        let seen = south.get("/wishes").await.assert_status(200);
        assert_eq!(seen.json::<Slice<Wish>>().items.len(), 0);
        // A user without a company, or with a name that is not one.
        app.as_user("eve").get("/wishes").await.assert_status(403);
        let wrong = app.as_user("eve").with_tenant("north' or 1=1");
        wrong.get("/wishes").await.assert_status(403);
        // The request does not decide.
        let asks = app
            .as_user("eve")
            .get("/wishes")
            .header("X-Tenant", "north");
        asks.await.assert_status(403);
    }

    /// Over a port, the company of a test user travels with its name.
    #[scafra::test(server)]
    async fn a_company_is_known_over_a_port(app: TestApp) {
        let north = app.as_user("ada").with_tenant("north");
        let wish = json!({ "id": 0, "text": "a bike" });
        north.post("/wishes").json(&wish).await.assert_status(201);
        let seen = north.get("/wishes").await.assert_status(200);
        assert_eq!(seen.json::<Slice<Wish>>().items.len(), 1);
        let south = app.as_user("bob").with_tenant("south");
        let seen = south.get("/wishes").await.assert_status(200);
        assert_eq!(seen.json::<Slice<Wish>>().items.len(), 0);
    }

    /// The function has no argument for the company, so nobody would notice in
    /// a review that its results are different for each.
    #[scafra::test]
    async fn what_is_remembered_belongs_to_one_company(app: TestApp) {
        let north = app.as_user("ada").with_tenant("north");
        let south = app.as_user("ada").with_tenant("south");
        let wish = json!({ "id": 0, "text": "a bike" });
        let add = |company: &TestApp| {
            let request = company.post("/wishes").json(&wish);
            request.header("Idempotency-Key", "1")
        };
        let first = add(&north).await.assert_status(201);
        let count = |company: &TestApp| company.get("/wishes/count");
        assert_eq!(count(&north).await.json::<i64>(), 1);
        assert_eq!(count(&south).await.json::<i64>(), 0);
        // The same name and the same key, and still somebody else.
        let other = add(&south).await.assert_status(201);
        assert_ne!(first.json::<Wish>().id, other.json::<Wish>().id);
        let again = add(&north).await.assert_status(201);
        assert_eq!(first.json::<Wish>().id, again.json::<Wish>().id);
        assert_eq!(count(&north).await.json::<i64>(), 1, "still remembered");
    }

    #[scafra::test(config(
        "data.tenants.from" = "header",
        "data.tenants.header" = "X-Tenant"
    ))]
    async fn a_gateway_can_name_the_company(app: TestApp) {
        let ada = app.as_user("ada");
        let wish = json!({ "id": 0, "text": "a bike" });
        let add = ada.post("/wishes").header("X-Tenant", "north").json(&wish);
        add.await.assert_status(201);
        for (tenant, count) in [("north", 1), ("south", 0)] {
            let seen = ada.get("/wishes").header("X-Tenant", tenant).await;
            assert_eq!(seen.json::<Slice<Wish>>().items.len(), count, "{tenant}");
        }
        ada.get("/wishes").await.assert_status(403);
        // Not for a user of another company.
        let bob = app.as_user("bob").with_tenant("south");
        let asks = bob.get("/wishes").header("X-Tenant", "north").await;
        asks.assert_status(403);
    }

    #[scafra::test(config(
        "data.tenants.from" = "subdomain",
        "data.tenants.domain" = "shop.example"
    ))]
    async fn an_address_can_name_the_company(app: TestApp) {
        let ada = app.as_user("ada");
        let wish = json!({ "id": 0, "text": "a bike" });
        let add = ada
            .post("/wishes")
            .header("Host", "north.shop.example")
            .json(&wish);
        add.await.assert_status(201);
        for (host, status) in [
            ("north.shop.example:8080", 200),
            ("shop.example", 403),
            ("north.shop.example.evil.example", 403),
            ("northshop.example", 403),
        ] {
            let seen = ada.get("/wishes").header("Host", host).await;
            assert_eq!(seen.status, status, "{host}");
        }
    }
}
