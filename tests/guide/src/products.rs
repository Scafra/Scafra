use scafra::prelude::*;
use serde::Serialize;

#[derive(Serialize, Schema)]
pub struct Product {
    id: u32,
    name: &'static str,
}

// [versions]
#[controller("/api/{version}/products", version = 2)]
pub struct Products;

#[routes]
impl Products {
    #[get("/{id}")]
    async fn show(&self, Path(id): Path<u32>) -> Json<Product> {
        Json(Product { id, name: "Cup" })
    }

    #[version(1)]
    #[get("/{id}")]
    async fn show_old(&self, Path(id): Path<u32>) -> Json<u32> {
        Json(id)
    }
}
// [/versions]
