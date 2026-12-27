//! SeaORM beside a repository.

use scafra::prelude::*;
use scafra_data_seaorm::Orm;
use sea_orm::{ActiveModelTrait, ActiveValue::Set, EntityTrait, IntoActiveModel, PaginatorTrait};
use serde::{Deserialize, Serialize};

mod cake {
    use sea_orm::entity::prelude::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel, serde::Serialize)]
    #[sea_orm(table_name = "cakes")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: i64,
        pub name: String,
        pub sold: bool,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

#[derive(Debug, Clone, Serialize, Deserialize, Entity, Schema)]
#[entity(table = "sales")]
pub struct Sale {
    #[id]
    pub id: i64,
    pub cake: String,
}

#[repository]
pub trait Sales: Crud<Sale, i64> {}

#[service]
pub struct Bakery {
    orm: Orm,
    sales: Arc<dyn Sales>,
}

impl Bakery {
    pub async fn bake(&self, name: &str) -> Result<cake::Model, DataError> {
        let cake = cake::ActiveModel {
            name: Set(name.to_owned()),
            sold: Set(false),
            ..Default::default()
        };
        Ok(cake.insert(&self.orm).await?)
    }

    pub async fn find(&self, id: i64) -> Result<cake::Model, DataError> {
        let cake = cake::Entity::find_by_id(id).one(&self.orm).await?;
        cake.ok_or(DataError::NotFound)
    }

    #[transactional]
    pub async fn sell(&self, id: i64, fails: bool) -> Result<Sale, DataError> {
        let mut cake = self.find(id).await?.into_active_model();
        cake.sold = Set(true);
        let cake = cake.update(&self.orm).await?;
        let sale = self.sales.insert(Sale {
            id: 0,
            cake: cake.name,
        });
        let sale = sale.await?;
        if fails {
            return Err(DataError::NotFound);
        }
        Ok(sale)
    }
}

#[post("/cakes/{id}")]
#[public]
async fn bake(bakery: Arc<Bakery>, Path(name): Path<String>) -> Result<Json<i64>> {
    Ok(Json(bakery.bake(&name).await?.id))
}

#[post("/cakes/{id}/sale")]
#[public]
async fn sell(
    bakery: Arc<Bakery>,
    Path(id): Path<i64>,
    Json(fails): Json<bool>,
) -> Result<Json<Sale>> {
    Ok(Json(bakery.sell(id, fails).await?))
}

#[get("/cakes/{id}")]
#[public]
async fn state(
    bakery: Arc<Bakery>,
    orm: Orm,
    sales: Arc<dyn Sales>,
    Path(id): Path<i64>,
) -> Result<Json<(bool, u64, i64)>> {
    let sold = bakery.find(id).await?.sold;
    let cakes = cake::Entity::find().count(&orm).await;
    let cakes = cakes.map_err(DataError::from)?;
    Ok(Json((sold, cakes, sales.count().await?)))
}

#[cfg(test)]
mod tests {
    use scafra::{data::record_queries, test::TestApp};

    #[scafra::test]
    async fn seaorm_and_repositories_have_one_outcome(app: TestApp) {
        let cake = app.post("/cakes/carrot").await.assert_status(200);
        let cake = format!("/cakes/{}", cake.json::<i64>());
        let sale = format!("{cake}/sale");
        app.post(&sale).json(&true).await.assert_status(404);
        let state = app.get(&cake).await.json::<(bool, u64, i64)>();
        assert_eq!(state, (false, 1, 0));

        let (sold, queries) = record_queries(async { app.post(&sale).json(&false).await }).await;
        sold.assert_status(200);
        assert!(queries.len() >= 3, "{queries:?}");
        let state = app.get(&cake).await.json::<(bool, u64, i64)>();
        assert_eq!(state, (true, 1, 1));
    }

    #[scafra::test]
    async fn errors_of_seaorm_become_responses(app: TestApp) {
        app.post("/cakes/plum").await.assert_status(200);
        app.post("/cakes/plum").await.assert_status(409);
    }
}
