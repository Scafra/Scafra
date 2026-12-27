use scafra::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, Entity, Schema)]
#[entity(table = "books")]
pub struct Book {
    #[id]
    pub id: i64,
    pub title: String,
    pub author: String,
}

#[repository]
pub trait Books: Crud<Book, i64> {
    #[query("select * from books where author = :author order by title")]
    async fn by_author(&self, author: &str, page: Page) -> Result<Slice<Book>, DataError>;
}

#[derive(Debug, Serialize, Deserialize, Validate, Schema)]
pub struct NewBook {
    #[validate(length(min = 1, max = 200))]
    pub title: String,
    #[validate(length(min = 1, max = 100))]
    pub author: String,
}

#[derive(Deserialize, Schema)]
struct Filter {
    author: String,
}

/// Lists the books of an author.
#[get("/books")]
#[public]
async fn list(
    books: Arc<dyn Books>,
    Query(filter): Query<Filter>,
    Query(page): Query<Page>,
) -> Result<Json<Slice<Book>>> {
    Ok(Json(books.by_author(&filter.author, page).await?))
}

/// Finds one book.
#[get("/books/{id}")]
#[public]
async fn find(books: Arc<dyn Books>, Path(id): Path<i64>) -> Result<Json<Book>> {
    Ok(Json(books.get(&id).await?))
}

/// Adds a book.
#[post("/books")]
#[roles("librarian")]
async fn add(books: Arc<dyn Books>, Valid(new): Valid<Json<NewBook>>) -> Result<Created<Book>> {
    let book = Book {
        id: 0,
        title: new.title,
        author: new.author,
    };
    Ok(Created::new(books.insert(book).await?))
}
