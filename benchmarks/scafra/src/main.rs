//! The application of the comparison. See ../README.md.

use askama::Template;
use scafra::prelude::*;
use scafra_views::View;
use serde::{Deserialize, Serialize};

#[derive(Serialize)]
struct Greeting {
    message: String,
}

#[get("/json/{name}")]
#[public]
async fn json(Path(name): Path<String>) -> Json<Greeting> {
    Json(Greeting {
        message: format!("Hello, {name}!"),
    })
}

#[derive(Debug, Clone, Serialize, Entity)]
#[entity(table = "products")]
pub struct Product {
    #[id(assigned)]
    pub id: i64,
    pub name: String,
    pub price: i64,
    pub stock: i64,
}

#[repository]
pub trait Products: Crud<Product, i64> {
    #[query("select id, name, price, stock from products order by id limit 20")]
    async fn first(&self) -> Result<Vec<Product>, DataError>;

    #[query("update products set stock = stock + :change where id = :id returning id, name, price, stock")]
    async fn restock(&self, id: i64, change: i64) -> Result<Option<Product>, DataError>;
}

#[get("/products/{id}")]
#[public]
async fn read(products: Arc<dyn Products>, Path(id): Path<i64>) -> Result<Json<Product>> {
    Ok(Json(products.get(&id).await?))
}

#[derive(Deserialize, Validate)]
struct Change {
    #[validate(range(min = -100, max = 100))]
    change: i64,
}

#[put("/products/{id}/stock")]
#[public]
async fn write(
    products: Arc<dyn Products>,
    Path(id): Path<i64>,
    Valid(input): Valid<Json<Change>>,
) -> Result<Json<Product>> {
    let product = products.restock(id, input.change).await?;
    Ok(Json(product.ok_or(AppError::NotFound)?))
}

#[derive(Template)]
#[template(path = "products.html")]
struct ProductsPage {
    products: Vec<Product>,
}

#[get("/page")]
#[public]
async fn page(products: Arc<dyn Products>) -> Result<View<ProductsPage>> {
    let products = products.first().await?;
    Ok(View(ProductsPage { products }))
}

#[derive(Serialize)]
struct Me {
    name: String,
    editor: bool,
}

#[get("/me")]
#[authenticated]
async fn me(user: CurrentUser) -> Json<Me> {
    Json(Me {
        name: user.name().unwrap_or_default().to_owned(),
        editor: user.has_role("editor"),
    })
}

#[scafra::main]
async fn main() {}
