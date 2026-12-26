//! The same addresses in two versions of the API.

use scafra::prelude::*;

scafra::boundary!();

pub const PRODUCTS: u32 = 3;

#[controller("/api/{version}/products", version = 2)]
pub struct Products;

#[routes]
impl Products {
    /// Shows a product.
    #[get("/{id}")]
    async fn show(&self, Path(id): Path<u32>) -> Json<String> {
        Json(format!("product {id}"))
    }

    /// The first version answered with a number.
    #[version(1)]
    #[get("/{id}")]
    async fn show_old(&self, Path(id): Path<u32>) -> Json<u32> {
        Json(id)
    }
}

/// Both versions are the same.
#[get("/brands")]
#[version(1, 2)]
async fn brands() -> &'static str {
    "acme"
}

/// Writes something else than its type says.
#[derive(serde::Serialize, Schema)]
struct Label {
    #[serde(serialize_with = "as_text")]
    size: u32,
}

fn as_text<S: serde::Serializer>(
    size: &u32,
    serializer: S,
) -> std::result::Result<S::Ok, S::Error> {
    serializer.collect_str(size)
}

#[get("/labels")]
async fn labels() -> Json<Vec<Label>> {
    Json(vec![Label { size: 3 }])
}
