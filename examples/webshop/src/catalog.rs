//! The products, and the pages that show them.

use askama::Template;
use scafra::prelude::*;
use scafra_views::View;
use serde::{Deserialize, Serialize};

use crate::{pages::Frame, settings::kroner};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, DbEnum)]
#[serde(rename_all = "lowercase")]
pub enum Category {
    Kitchen,
    Light,
    Living,
}

impl Category {
    pub const ALL: [Self; 3] = [Self::Kitchen, Self::Light, Self::Living];

    /// In an address and in a form.
    pub fn key(self) -> &'static str {
        match self {
            Self::Kitchen => "kitchen",
            Self::Light => "light",
            Self::Living => "living",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Kitchen => "Kitchen",
            Self::Light => "Light",
            Self::Living => "Living room",
        }
    }
}

#[derive(Debug, Clone, Entity)]
#[entity(table = "products")]
pub struct Product {
    #[id]
    pub id: i64,
    pub name: String,
    pub description: String,
    pub category: Category,
    pub price_cents: i64,
    pub stock: i64,
    pub picture: String,
    pub visible: bool,
    /// Goes up with every change, also when one is sold. A form of the staff
    /// can therefore not write an old number over a new one.
    #[version]
    pub version: i64,
}

impl Product {
    pub fn price(&self) -> String {
        kroner(self.price_cents)
    }

    pub fn picture(&self) -> String {
        asset(&format!("products/{}", self.picture))
    }
}

#[repository]
pub trait Products: Crud<Product, i64> {
    #[query("select * from products where visible = true order by category, id")]
    async fn for_sale(&self) -> Result<Vec<Product>, DataError>;

    #[query("select * from products where visible = true and category = :category order by id")]
    async fn in_category(&self, category: Category) -> Result<Vec<Product>, DataError>;

    #[query(
        "select * from products
         where visible = true and (name like :pattern or description like :pattern)
         order by name limit 50"
    )]
    async fn like(&self, pattern: &str) -> Result<Vec<Product>, DataError>;

    #[query("select * from products order by category, id")]
    async fn everything(&self) -> Result<Vec<Product>, DataError>;

    /// Changes nothing when there are too few, also when two people want the
    /// last one at the same time.
    #[query(
        "update products set stock = stock - :quantity, version = version + 1
         where id = :id and visible = true and stock >= :quantity"
    )]
    async fn take(&self, id: i64, quantity: i64) -> Result<u64, DataError>;

    #[query("update products set stock = stock + :quantity, version = version + 1 where id = :id")]
    async fn put_back(&self, id: i64, quantity: i64) -> Result<u64, DataError>;
}

#[derive(Template)]
#[template(path = "products.html")]
struct ProductsPage {
    frame: Frame,
    title: String,
    question: String,
    products: Vec<Product>,
}

#[get("/")]
#[public]
async fn front(frame: Frame, products: Arc<dyn Products>) -> Result<View<ProductsPage>> {
    Ok(View(ProductsPage {
        frame,
        title: String::new(),
        question: String::new(),
        products: products.for_sale().await?,
    }))
}

#[get("/categories/{category}")]
#[public]
async fn category(
    frame: Frame,
    products: Arc<dyn Products>,
    Path(category): Path<String>,
) -> Result<View<ProductsPage>> {
    let category = Category::ALL
        .into_iter()
        .find(|known| known.key() == category)
        .ok_or(AppError::NotFound)?;
    Ok(View(ProductsPage {
        frame,
        title: category.title().to_owned(),
        question: String::new(),
        products: products.in_category(category).await?,
    }))
}

#[derive(Deserialize)]
struct Question {
    #[serde(default)]
    q: String,
}

#[get("/search")]
#[public]
#[limits(rate = "60/1m")]
async fn search(
    frame: Frame,
    products: Arc<dyn Products>,
    Query(Question { q }): Query<Question>,
) -> Result<View<ProductsPage>> {
    let question = q.trim().chars().take(100).collect::<String>();
    let found = if question.is_empty() {
        Vec::new()
    } else {
        // `%` and `_` mean something to the database.
        let pattern = format!("%{}%", question.replace(['%', '_'], " "));
        products.like(&pattern).await?
    };
    Ok(View(ProductsPage {
        frame,
        title: format!("Search: {question}"),
        question,
        products: found,
    }))
}

#[derive(Template)]
#[template(path = "product.html")]
struct ProductPage {
    frame: Frame,
    product: Product,
}

#[get("/products/{id}")]
#[public]
async fn product(
    frame: Frame,
    products: Arc<dyn Products>,
    Path(id): Path<i64>,
) -> Result<View<ProductPage>> {
    let product = products.get(&id).await?;
    if !product.visible {
        return Err(AppError::NotFound);
    }
    Ok(View(ProductPage { frame, product }))
}
