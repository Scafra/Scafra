use async_graphql::{EmptyMutation, EmptySubscription, Object, Schema};
use scafra::prelude::*;
use scafra_graphql::{Answer, GraphQl, HasRole};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, Entity, async_graphql::SimpleObject)]
#[entity(table = "books")]
pub struct Book {
    #[id]
    pub id: i64,
    pub title: String,
}

#[repository]
pub trait Books: Crud<Book, i64> {}

// [graphql]
#[service]
pub struct Queries {
    books: Arc<dyn Books>,
}

#[Object]
impl Queries {
    /// Finds a book.
    #[graphql(guard = "HasRole(\"clerk\")")]
    async fn book(&self, id: i64) -> Answer<Book> {
        Ok(self.books.get(&id).await?)
    }
}

#[provides]
pub fn graphql(queries: Arc<Queries>) -> GraphQl {
    GraphQl::new(Schema::build(queries, EmptyMutation, EmptySubscription))
}
// [/graphql]
