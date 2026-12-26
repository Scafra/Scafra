use std::time::Duration;

use scafra::{
    data::chrono::{DateTime, Utc},
    prelude::*,
    Clock, EventError,
};
use scafra_mail::{Mail, MailError, Mailer};
use serde::{Deserialize, Serialize};

use crate::books::{Book, Books};

#[derive(Debug, Clone, Serialize, Deserialize, Entity, Schema)]
#[entity(table = "loans")]
pub struct Loan {
    #[id]
    pub id: i64,
    pub book_id: i64,
    pub reader: String,
    pub due: DateTime<Utc>,
    pub returned: bool,
}

#[repository]
pub trait Loans: Crud<Loan, i64> {
    #[query("select * from loans where book_id = :book and not returned")]
    async fn open_for(&self, book: i64) -> Result<Option<Loan>, DataError>;

    #[query("select * from loans where not returned and due < :now order by id")]
    async fn late(&self, now: DateTime<Utc>) -> Result<Vec<Loan>, DataError>;
}

#[derive(Debug, Serialize, Deserialize, Config)]
#[config(prefix = "library")]
#[serde(default)]
pub struct LibrarySettings {
    pub loan_days: u64,
}

impl Default for LibrarySettings {
    fn default() -> Self {
        Self { loan_days: 14 }
    }
}

#[derive(Debug, Problem)]
pub enum LoanError {
    #[problem(
        status = 409,
        code = "book_is_out",
        detail = "Another reader has the book."
    )]
    BookIsOut,
    #[problem(from)]
    Data(DataError),
    #[problem(from)]
    Event(EventError),
}

/// Others can react to it, and the service does not know them.
pub struct BookLent {
    pub book: Book,
    pub loan: Loan,
}

#[service]
pub struct LoanService {
    books: Arc<dyn Books>,
    loans: Arc<dyn Loans>,
    events: Events,
    clock: Clock,
    settings: Settings<LibrarySettings>,
}

impl LoanService {
    /// The loan and what the listeners save are kept together, or not at all.
    #[transactional]
    pub async fn lend(&self, book: i64, reader: &str) -> Result<Loan, LoanError> {
        let book = self.books.get(&book).await?;
        if self.loans.open_for(book.id).await?.is_some() {
            return Err(LoanError::BookIsOut);
        }
        let days = Duration::from_secs(self.settings.loan_days * 24 * 3600);
        let loan = Loan {
            id: 0,
            book_id: book.id,
            reader: reader.to_owned(),
            due: (self.clock.now() + days).into(),
            returned: false,
        };
        let loan = self.loans.insert(loan).await?;
        self.events
            .publish(BookLent {
                book,
                loan: loan.clone(),
            })
            .await?;
        Ok(loan)
    }
}

/// Runs when the loan is saved, and the reader does not wait for it.
#[on_event(after_commit, background)]
async fn confirm(event: &BookLent, mailer: Mailer) -> Result<(), MailError> {
    let mail = Mail::to(&event.loan.reader)
        .subject(format!("You borrowed {}", event.book.title))
        .text(format!(
            "Bring it back before {}.",
            event.loan.due.date_naive()
        ));
    mailer.send(mail).await
}

/// Every morning, once, whatever the number of instances is.
#[scheduled(cron = "0 7 * * *", timezone = "Europe/Copenhagen", lock)]
async fn remind(loans: Arc<dyn Loans>, clock: Clock, mailer: Mailer) -> Result<()> {
    for loan in loans.late(clock.now().into()).await? {
        let mail = Mail::to(&loan.reader)
            .subject("Your book is late")
            .text(format!("Please return book {}.", loan.book_id));
        mailer.send(mail).await?;
    }
    Ok(())
}

/// Lends a book to the user that is signed in.
#[post("/books/{id}/loans")]
#[authenticated]
async fn lend(
    loans: Arc<LoanService>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> Result<Created<Loan>, LoanError> {
    let reader = user.name().unwrap_or_default();
    Ok(Created::new(loans.lend(id, reader).await?))
}
