# Scafra for people who know Spring Boot

This guide builds one application twice: in Spring Boot 4.2 with Java 21, and in Scafra. Readers borrow books, one reader at a time, get a mail, and hear from the library when a book is late. Both have a database, migrations, validation, roles, a health check and the same three tests.

The complete code is in [`examples/library`](../../examples/library) and [`examples/library/compare/spring`](../../examples/library/compare/spring). The blocks below are copied from there, so all of it has run.

## The words

| Spring Boot | Scafra |
|---|---|
| `@SpringBootApplication` | `#[scafra::main]` |
| `@Service`, `@Component` | `#[service]` |
| `@Bean` | `#[provides]` |
| Constructor injection | The fields of the struct |
| `@Primary`, `@Qualifier` | `#[service(default)]`, `#[qualifier(Primary)]` |
| `@ConditionalOnProperty` | `when = "mail.enabled"` |
| `@ConfigurationProperties` | `#[derive(Config)]` and `Settings<T>` |
| `application-dev.yaml` | `application-dev.yaml` |
| `@RestController`, `@GetMapping` | `#[controller]`, `#[get]`, or a function with `#[get]` |
| `@Valid`, Bean Validation | `Valid<...>`, `#[derive(Validate)]` |
| `ProblemDetail`, `@ExceptionHandler` | `#[derive(Problem)]` |
| `JpaRepository` | `trait Books: Crud<Book, i64>` |
| `@Query` | `#[query("...")]`, checked against the migrations by the compiler |
| `@Transactional` | `#[transactional]` |
| Flyway | `migrations/`, and `scafra db migrate` |
| `@TransactionalEventListener` | `#[on_event(after_commit)]` |
| `@Async` | `background`, or `Tasks::spawn` |
| `@Scheduled`, ShedLock | `#[scheduled(cron = "...", lock)]` |
| `@Cacheable`, `@Retryable` | `#[cached]`, `#[retry]` |
| `@PreAuthorize` | `#[roles]`, `#[scopes]`, `#[authorize(...)]` |
| Actuator, Micrometer | `actuator`, `Meter` and OpenTelemetry |
| `@SpringBootTest`, `MockMvc` | `#[scafra::test]`, `TestApp` |
| `@Autowired` in a test | an argument of the test: `orders: Arc<dyn Orders>` |
| `@MockitoBean` | `#[scafra::test(replace(...))]` |
| DevTools | `scafra dev` |

## What is different

- **There is no container at run time.** The build writes the code that creates the components. A missing or ambiguous component is an error from the compiler and not from the first start.
- **There are no proxies.** `#[transactional]` works on every method, also when a method calls another in the same struct, and on private methods.
- **An entity is a plain value.** There is no session that watches it, no lazy loading and no `LazyInitializationException`. Changing a field saves nothing until you call `update`. Load children with `ChildrenOf`.
- **Every route is closed** when `security.enabled` is true, as with Spring Security. A role is written on the route, and checked before the body is read.
- **Errors are values.** `?` sends an error on, and the signature says which errors there are.

## Start

```bash
scafra new library --kind crud
cd library
scafra dev
```

`scafra dev` starts a PostgreSQL in Docker when there is none, applies the migrations and restarts on changes. The example uses SQLite instead, so it runs without Docker.

## Data

Spring Boot:

<!-- code: examples/library/compare/spring/src/main/java/com/example/library/books/Book.java `public class Book` -->
```java
@Entity
@Table(name = "books")
public class Book {

    @Id
    @GeneratedValue(strategy = GenerationType.IDENTITY)
    private Long id;
    private String title;
    private String author;

    protected Book() {}

    public Book(String title, String author) {
        this.title = title;
        this.author = author;
    }

    public Long getId() {
        return id;
    }

    public String getTitle() {
        return title;
    }

    public String getAuthor() {
        return author;
    }
}
```

<!-- code: examples/library/compare/spring/src/main/java/com/example/library/books/BookRepository.java `public interface BookRepository` -->
```java
public interface BookRepository extends JpaRepository<Book, Long> {

    Slice<Book> findByAuthorOrderByTitle(String author, Pageable page);
}
```

Scafra:

<!-- code: examples/library/src/books.rs `pub struct Book {` -->
```rust
#[derive(Debug, Clone, Serialize, Deserialize, Entity, Schema)]
#[entity(table = "books")]
pub struct Book {
    #[id]
    pub id: i64,
    pub title: String,
    pub author: String,
}
```

<!-- code: examples/library/src/books.rs `pub trait Books` -->
```rust
#[repository]
pub trait Books: Crud<Book, i64> {
    #[query("select * from books where author = :author order by title")]
    async fn by_author(&self, author: &str, page: Page) -> Result<Slice<Book>, DataError>;
}
```

The columns are fields, and the repository has `get`, `find`, `insert`, `update` and `delete`. The compiler reads the SQL and the migrations, so a column that does not exist stops the build.

## Routes

Spring Boot:

<!-- code: examples/library/compare/spring/src/main/java/com/example/library/books/BookController.java `class BookController` -->
```java
@RestController
@RequestMapping("/books")
class BookController {

    private final BookRepository books;

    BookController(BookRepository books) {
        this.books = books;
    }

    @GetMapping
    Slice<Book> list(@RequestParam String author, Pageable page) {
        return books.findByAuthorOrderByTitle(author, page);
    }

    @GetMapping("/{id}")
    Book find(@PathVariable long id) {
        return books.findById(id)
                .orElseThrow(() -> new ResponseStatusException(HttpStatus.NOT_FOUND));
    }

    @PostMapping
    @ResponseStatus(HttpStatus.CREATED)
    Book add(@Valid @RequestBody NewBook book) {
        return books.save(new Book(book.title(), book.author()));
    }
}
```

Scafra:

<!-- code: examples/library/src/books.rs `async fn list` -->
```rust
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
```

<!-- code: examples/library/src/books.rs `async fn find` -->
```rust
/// Finds one book.
#[get("/books/{id}")]
#[public]
async fn find(books: Arc<dyn Books>, Path(id): Path<i64>) -> Result<Json<Book>> {
    Ok(Json(books.get(&id).await?))
}
```

<!-- code: examples/library/src/books.rs `async fn add` -->
```rust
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
```

A function is enough for a route. A controller with fields is there too, for routes that share a path or components.

## The service

Spring Boot:

<!-- code: examples/library/compare/spring/src/main/java/com/example/library/loans/LoanService.java `public Loan lend` -->
```java
@Transactional
public Loan lend(long id, String reader) {
    var book = books.findById(id)
            .orElseThrow(() -> new ResponseStatusException(HttpStatus.NOT_FOUND));
    if (loans.existsByBookIdAndReturnedFalse(id)) {
        throw new BookIsOutException();
    }
    var due = clock.instant().plus(Duration.ofDays(settings.loanDays()));
    var loan = loans.save(new Loan(id, reader, due));
    events.publishEvent(new BookLent(book, loan));
    return loan;
}
```

Scafra:

<!-- code: examples/library/src/loans.rs `pub struct LoanService` -->
```rust
#[service]
pub struct LoanService {
    books: Arc<dyn Books>,
    loans: Arc<dyn Loans>,
    events: Events,
    clock: Clock,
    settings: Settings<LibrarySettings>,
}
```

<!-- code: examples/library/src/loans.rs `pub async fn lend(` -->
```rust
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
```

`books.get` answers 404 by itself when there is no such book, because `?` passes the error on.

## A rule that is broken

Spring Boot:

<!-- code: examples/library/compare/spring/src/main/java/com/example/library/loans/BookIsOutException.java `public class BookIsOutException` -->
```java
public class BookIsOutException extends ErrorResponseException {

    public BookIsOutException() {
        super(HttpStatus.CONFLICT, problem(), null);
    }

    private static ProblemDetail problem() {
        var problem = ProblemDetail.forStatusAndDetail(
                HttpStatus.CONFLICT, "Another reader has the book.");
        problem.setProperty("code", "book_is_out");
        return problem;
    }
}
```

Scafra:

<!-- code: examples/library/src/loans.rs `pub enum LoanError` -->
```rust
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
```

Both send `application/problem+json`, and the response is in the OpenAPI document.

## After the commit, and every morning

Spring Boot:

<!-- code: examples/library/compare/spring/src/main/java/com/example/library/loans/LoanMails.java `class LoanMails` -->
```java
@Component
class LoanMails {

    private final LoanRepository loans;
    private final MailSender mailer;
    private final Clock clock;
    private final LibraryProperties settings;

    LoanMails(LoanRepository loans, MailSender mailer, Clock clock, LibraryProperties settings) {
        this.loans = loans;
        this.mailer = mailer;
        this.clock = clock;
        this.settings = settings;
    }

    @Async
    @TransactionalEventListener
    void confirm(BookLent event) {
        var due = LocalDate.ofInstant(event.loan().getDue(), ZoneOffset.UTC);
        send(event.loan().getReader(),
                "You borrowed " + event.book().getTitle(),
                "Bring it back before " + due + ".");
    }

    @Scheduled(cron = "0 0 7 * * *", zone = "Europe/Copenhagen")
    @SchedulerLock(name = "remind")
    void remind() {
        for (var loan : loans.findByReturnedFalseAndDueBeforeOrderById(clock.instant())) {
            send(loan.getReader(),
                    "Your book is late",
                    "Please return book " + loan.getBookId() + ".");
        }
    }

    private void send(String to, String subject, String text) {
        var mail = new SimpleMailMessage();
        mail.setFrom(settings.sender());
        mail.setTo(to);
        mail.setSubject(subject);
        mail.setText(text);
        mailer.send(mail);
    }
}
```

Scafra:

<!-- code: examples/library/src/loans.rs `async fn confirm` -->
```rust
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
```

<!-- code: examples/library/src/loans.rs `async fn remind` -->
```rust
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
```

The lock is in the database and needs no library and no table of your own.

## A test

Spring Boot:

<!-- code: examples/library/compare/spring/src/test/java/com/example/library/LibraryTests.java `void theReaderGetsAMail` -->
```java
@Test
void theReaderGetsAMail() throws Exception {
    http.perform(post("/books/{id}/loans", add()).with(user("ada@example.com")));
    var mail = ArgumentCaptor.forClass(SimpleMailMessage.class);
    verify(mailer, timeout(5000)).send(mail.capture());
    assertThat(mail.getValue().getTo()).containsExactly("ada@example.com");
    assertThat(mail.getValue().getSubject()).isEqualTo("You borrowed Dune");
}
```

Scafra:

<!-- code: examples/library/src/tests.rs `async fn the_reader_gets_a_mail` -->
```rust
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
```

Each test has a database of its own. Mail is kept and not sent, and `settle` waits for the work in the background.

## Then what

- [Move an existing application](README.md#move-an-existing-application) a route at a time.
- [The guide](../guide.md) has every feature with a short example.
- [The catalogue](../catalogue.md) lists what `scafra add` can add.
- `scafra explain SCF0101` explains an error with that code.
