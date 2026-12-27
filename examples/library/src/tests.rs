use scafra::test::TestApp;
use scafra_mail::Outbox;

use crate::{
    books::{Book, NewBook},
    loans::Loan,
};

async fn add(app: &TestApp) -> Book {
    let librarian = app.as_user("kim@example.com").with_roles(["librarian"]);
    let new = NewBook {
        title: "Dune".to_owned(),
        author: "Frank Herbert".to_owned(),
    };
    librarian
        .post("/books")
        .json(&new)
        .await
        .assert_status(201)
        .json()
}

#[scafra::test]
async fn a_book_has_one_reader_at_a_time(app: TestApp) {
    let book = add(&app).await;
    let address = format!("/books/{}/loans", book.id);

    let ada = app.as_user("ada@example.com");
    let loan: Loan = ada.post(&address).await.assert_status(201).json();
    assert_eq!(loan.reader, "ada@example.com");

    let bo = app.as_user("bo@example.com");
    let refused = bo.post(&address).await.assert_status(409);
    assert_eq!(refused.json::<serde_json::Value>()["code"], "book_is_out");
}

#[scafra::test]
async fn the_reader_gets_a_mail(app: TestApp) {
    let book = add(&app).await;
    let ada = app.as_user("ada@example.com");
    ada.post(&format!("/books/{}/loans", book.id))
        .await
        .assert_status(201);

    app.settle().await;
    let mail = app
        .shared::<Outbox>()
        .last_to("ada@example.com")
        .expect("a mail");
    assert_eq!(mail.subject, "You borrowed Dune");
}

#[scafra::test]
async fn only_a_librarian_adds_books(app: TestApp) {
    let new = NewBook {
        title: String::new(),
        author: "Nobody".to_owned(),
    };
    app.post("/books").json(&new).await.assert_status(401);
    let ada = app.as_user("ada@example.com");
    ada.post("/books").json(&new).await.assert_status(403);
    let librarian = app.as_user("kim@example.com").with_roles(["librarian"]);
    librarian.post("/books").json(&new).await.assert_status(400);
}
