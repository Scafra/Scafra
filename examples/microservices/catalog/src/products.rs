use scafra::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, Entity, Schema)]
#[entity(table = "products")]
pub struct Product {
    #[id]
    pub id: i64,
    #[search]
    pub name: String,
    #[search]
    pub price_cents: i64,
    pub stock: i64,
}

#[repository]
pub trait Products: Crud<Product, i64> {
    /// Changes nothing when there are too few, also when two callers want the
    /// last one at the same time.
    #[query("update products set stock = stock - :quantity where id = :id and stock >= :quantity")]
    async fn take(&self, id: i64, quantity: i64) -> Result<u64, DataError>;

    #[query("update products set stock = stock + :quantity where id = :id")]
    async fn put_back(&self, id: i64, quantity: i64) -> Result<u64, DataError>;
}

/// What can be bought. `?price_cents.lt=10000&sort=name` works too.
#[public]
#[get("/products")]
async fn list(
    products: Arc<dyn Products>,
    search: Search<Product>,
) -> Result<Json<Slice<Product>>> {
    Ok(Json(products.search(&search).await?))
}

#[public]
#[get("/products/{id}")]
async fn find(products: Arc<dyn Products>, Path(id): Path<i64>) -> Result<Json<Product>> {
    Ok(Json(products.get(&id).await?))
}
