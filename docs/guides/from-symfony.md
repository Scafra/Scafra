# Scafra for people who know Symfony

This guide builds one application twice: in Symfony 7.4 with PHP 8.3, and in Scafra. Readers borrow books, one reader at a time, get a mail, and hear from the library when a book is late. Both have a database, migrations, validation, roles, a health check and the same three tests.

The complete code is in [`examples/library`](../../examples/library) and [`examples/library/compare/symfony`](../../examples/library/compare/symfony). The blocks below are copied from there, so all of it has run.

## The words

| Symfony | Scafra |
|---|---|
| `bin/console` | `scafra` |
| `make:entity`, `make:crud` | `scafra generate resource` |
| Autowiring, `services.yaml` | `#[service]`, found by the build |
| `#[Autowire(param: ...)]` | `Settings<T>` |
| `#[AsAlias]`, tagged services | `#[service]` for a trait, `Vec<Arc<dyn Trait>>` |
| Bundles, Flex recipes | Extensions, and `scafra add` |
| `#[Route]` | `#[get]`, `#[post]` and the others |
| `#[MapRequestPayload]` | `Valid<Json<NewBook>>` |
| `#[MapQueryParameter]` | `Query<Filter>` |
| `#[MapEntity]` | `books.get(&id).await?`, which answers 404 |
| Validator constraints | `#[derive(Validate)]` |
| Doctrine ORM | `trait Books: Crud<Book, i64>` and SQL |
| Doctrine migrations | `migrations/`, and `scafra db migrate` |
| `#[IsGranted]`, voters | `#[roles]`, `#[authorize(can_edit(document))]` |
| Security, firewalls | `security` in `application.yaml`, `scafra-session` and OIDC |
| EventDispatcher | `#[on_event]` |
| Messenger | `#[job]`, or `#[on_message]` with RabbitMQ, Kafka and NATS |
| Scheduler, `#[AsCronTask]` | `#[scheduled(cron = "...", lock)]` |
| Twig, Symfony UX | Typed templates and HTMX with `scafra add views` |
| HttpClient | `#[client]` |
| Mailer, Notifier | `scafra-mail`, `scafra-notifications` |
| Profiler | The Dev UI |
| `WebTestCase` | `#[scafra::test]`, `TestApp` |
| `static::getContainer()->get(...)` | an argument of the test: `orders: Arc<dyn Orders>` |

## What is different

- **The container is not compiled at the first request.** It is a part of the program, and it is checked when the program is built.
- **The application stays in memory**, and `#[job]` and `#[scheduled]` run in it. There is no `messenger:consume` to keep alive.
- **There is no unit of work.** An entity is a plain value, and `insert` and `update` save it. `#[transactional]` holds several of them together.
- **Every route is closed** when `security.enabled` is true, and `#[public]` opens one. There is no order of `access_control` to think about.
- **You deploy one file**, without PHP-FPM, a web server or a cache that must be warm.

## Start

```bash
scafra new library --kind crud
cd library
scafra dev
```

`scafra dev` starts a PostgreSQL in Docker when there is none, applies the migrations and restarts on changes. The example uses SQLite instead, so it runs without Docker.

## Data

Symfony:

<!-- code: examples/library/compare/symfony/src/Entity/Book.php `class Book` -->
```php
#[ORM\Entity(repositoryClass: BookRepository::class)]
#[ORM\Table(name: 'books')]
class Book
{
    #[ORM\Id, ORM\GeneratedValue, ORM\Column]
    public ?int $id = null;

    public function __construct(
        #[ORM\Column(length: 200)]
        public string $title,
        #[ORM\Column(length: 100)]
        public string $author,
    ) {
    }
}
```

<!-- code: examples/library/compare/symfony/src/Repository/LoanRepository.php `class LoanRepository` -->
```php
/** @extends ServiceEntityRepository<Loan> */
class LoanRepository extends ServiceEntityRepository
{
    public function __construct(ManagerRegistry $registry)
    {
        parent::__construct($registry, Loan::class);
    }

    public function openFor(int $book): ?Loan
    {
        return $this->findOneBy(['bookId' => $book, 'returned' => false]);
    }

    /** @return Loan[] */
    public function late(\DateTimeImmutable $now): array
    {
        return $this->createQueryBuilder('loan')
            ->where('loan.returned = false and loan.due < :now')
            ->setParameter('now', $now)
            ->orderBy('loan.id')
            ->getQuery()
            ->getResult();
    }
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

<!-- code: examples/library/src/loans.rs `pub trait Loans` -->
```rust
#[repository]
pub trait Loans: Crud<Loan, i64> {
    #[query("select * from loans where book_id = :book and not returned")]
    async fn open_for(&self, book: i64) -> Result<Option<Loan>, DataError>;

    #[query("select * from loans where not returned and due < :now order by id")]
    async fn late(&self, now: DateTime<Utc>) -> Result<Vec<Loan>, DataError>;
}
```

The body of a repository is its SQL. The compiler checks it, and what it gives back, against the migrations.

## Routes

Symfony:

<!-- code: examples/library/compare/symfony/src/Controller/BookController.php `class BookController` -->
```php
#[Route('/books', format: 'json')]
class BookController extends AbstractController
{
    public function __construct(private BookRepository $books)
    {
    }

    #[Route('', methods: 'GET')]
    public function list(
        #[MapQueryParameter] string $author,
        #[MapQueryParameter] int $page = 0,
    ): JsonResponse {
        return $this->json($this->books->byAuthor($author, $page));
    }

    #[Route('/{id}', methods: 'GET')]
    public function find(#[MapEntity] Book $book): JsonResponse
    {
        return $this->json($book);
    }

    #[Route('', methods: 'POST')]
    #[IsGranted('ROLE_LIBRARIAN')]
    public function add(
        #[MapRequestPayload] NewBook $new,
        EntityManagerInterface $entities,
    ): JsonResponse {
        $book = new Book($new->title, $new->author);
        $entities->persist($book);
        $entities->flush();

        return $this->json($book, 201);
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

An argument is a component or a part of the request, as in Symfony.

## The service

Symfony:

<!-- code: examples/library/compare/symfony/src/Service/LoanService.php `class LoanService` -->
```php
class LoanService
{
    public function __construct(
        private EntityManagerInterface $entities,
        private LoanRepository $loans,
        private MessageBusInterface $bus,
        private ClockInterface $clock,
        #[Autowire(param: 'library.loan_days')] private int $loanDays,
    ) {
    }

    public function lend(Book $book, string $reader): Loan
    {
        return $this->entities->wrapInTransaction(function () use ($book, $reader) {
            if ($this->loans->openFor($book->id)) {
                throw new BookIsOut();
            }
            $due = $this->clock->now()->modify("+{$this->loanDays} days");
            $loan = new Loan($book->id, $reader, $due);
            $this->entities->persist($loan);
            $this->entities->flush();
            // The queue is a table in the same database, so it is part of this.
            $this->bus->dispatch(new BookLent($reader, $book->title, $due));

            return $loan;
        });
    }
}
```

<!-- code: examples/library/compare/symfony/src/Controller/LoanController.php `class LoanController` -->
```php
class LoanController extends AbstractController
{
    #[Route('/books/{id}/loans', methods: 'POST', format: 'json')]
    #[IsGranted('IS_AUTHENTICATED_FULLY')]
    public function lend(#[MapEntity] Book $book, LoanService $loans): JsonResponse
    {
        try {
            $loan = $loans->lend($book, $this->getUser()->getUserIdentifier());
        } catch (BookIsOut $error) {
            return $this->json(['code' => 'book_is_out', 'detail' => $error->getMessage()], 409);
        }

        return $this->json($loan, 201);
    }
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

<!-- code: examples/library/src/loans.rs `async fn lend(` -->
```rust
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
```

The error knows its own response, so no route has to catch it.

## After the commit

Symfony:

<!-- code: examples/library/compare/symfony/src/MessageHandler/ConfirmLoan.php `class ConfirmLoan` -->
```php
#[AsMessageHandler]
class ConfirmLoan
{
    public function __construct(
        private MailerInterface $mailer,
        #[Autowire(param: 'library.sender')] private string $sender,
    ) {
    }

    public function __invoke(BookLent $lent): void
    {
        $this->mailer->send((new Email())
            ->from($this->sender)
            ->to($lent->reader)
            ->subject("You borrowed {$lent->title}")
            ->text("Bring it back before {$lent->due->format('Y-m-d')}."));
    }
}
```

Scafra:

<!-- code: examples/library/src/loans.rs `pub struct BookLent` -->
```rust
/// Others can react to it, and the service does not know them.
pub struct BookLent {
    pub book: Book,
    pub loan: Loan,
}
```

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

`background` runs in this process and ends with it. A message in the queue of Doctrine survives a restart, and so does a `#[job]`.

## Every morning

Symfony:

<!-- code: examples/library/compare/symfony/src/Scheduler/RemindReaders.php `class RemindReaders` -->
```php
#[AsCronTask('0 7 * * *', timezone: 'Europe/Copenhagen')]
class RemindReaders
{
    public function __construct(
        private LoanRepository $loans,
        private ClockInterface $clock,
        private MailerInterface $mailer,
        #[Autowire(param: 'library.sender')] private string $sender,
    ) {
    }

    public function __invoke(): void
    {
        foreach ($this->loans->late($this->clock->now()) as $loan) {
            $this->mailer->send((new Email())
                ->from($this->sender)
                ->to($loan->reader)
                ->subject('Your book is late')
                ->text("Please return book {$loan->bookId}."));
        }
    }
}
```

<!-- code: examples/library/compare/symfony/src/Schedule.php `class Schedule` -->
```php
/** The tasks of `#[AsCronTask]` run on one instance only. */
#[AsSchedule]
class Schedule implements ScheduleProviderInterface
{
    public function __construct(private CacheInterface $cache, private LockFactory $locks)
    {
    }

    public function getSchedule(): SymfonySchedule
    {
        return (new SymfonySchedule())
            ->stateful($this->cache)
            ->lock($this->locks->createLock('schedule'));
    }
}
```

Scafra:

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

## A test

Symfony:

<!-- code: examples/library/compare/symfony/tests/LibraryTest.php `public function testTheReaderGetsAMail` -->
```php
public function testTheReaderGetsAMail(): void
{
    $book = $this->add();
    $this->postAs('ada', "/books/$book/loans");
    $this->assertEmailCount(1);
    $this->assertEmailSubjectContains($this->getMailerMessage(), 'You borrowed Dune');
    $this->assertEmailAddressContains($this->getMailerMessage(), 'To', 'ada@example.com');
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

Each test has a database of its own.

## Then what

- [Move an existing application](README.md#move-an-existing-application) a route at a time.
- [The guide](../guide.md) has every feature with a short example.
- [The catalogue](../catalogue.md) lists what `scafra add` can add.
- `scafra explain SCF0101` explains an error with that code.
