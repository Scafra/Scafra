# Scafra for people who know Laravel

This guide builds one application twice: in Laravel 13 with PHP 8.3, and in Scafra. Readers borrow books, one reader at a time, get a mail, and hear from the library when a book is late. Both have a database, migrations, validation, roles, a health check and the same three tests.

The complete code is in [`examples/library`](../../examples/library) and [`examples/library/compare/laravel`](../../examples/library/compare/laravel). The blocks below are copied from there, so all of it has run.

## The words

| Laravel | Scafra |
|---|---|
| `php artisan` | `scafra` |
| `php artisan make:model -mcr` | `scafra generate resource` |
| `routes/api.php` | `#[get("/books")]` on the function |
| Route model binding | `books.get(&id).await?`, which answers 404 |
| Service container, `app()` | `#[service]` and fields |
| Facades | Components as arguments, such as `mailer: Mailer` |
| `config()`, `.env` | `Settings<T>`, `application.yaml` and environment variables |
| Form requests | `Valid<Json<NewBook>>` and `#[roles]` |
| Eloquent | `trait Books: Crud<Book, i64>` and SQL |
| Migrations, `migrate` | `migrations/`, and `scafra db migrate` |
| Factories, seeders | `scafra db seed`, and `Order::make(1)` in tests |
| Blade, Livewire | Typed templates and HTMX with `scafra add views` |
| Breeze, Fortify | `scafra new --kind fullstack` |
| Sanctum | `scafra add api-keys`, or sessions |
| Gates, policies | `#[authorize(can_edit(document))]` |
| Queues, Horizon | `#[job]`, `Queue`, and the Dev UI |
| Events, listeners | `#[on_event]` |
| Scheduler, `onOneServer` | `#[scheduled(cron = "...", lock)]` |
| Notifications | `scafra-notifications` |
| Reverb, Echo | `scafra-channels` |
| Mailpit | The Dev UI shows the mails |
| Telescope | The Dev UI shows requests, queries and logs |
| Octane | Not needed: the application stays in memory |

## What is different

- **The application stays in memory.** It does not start again for each request, so a component can keep what it needs. There is no process for the queue and no cron line: `#[job]` and `#[scheduled]` run in the same program.
- **The compiler does what the tests of a PHP project do.** A misspelled column, a missing component or a wrong type stops the build.
- **A model has only its fields.** There is no `$book->loans` that sends a query when you do not expect it.
- **Fields are typed all the way.** What a client may send is a type of its own, so there is no `$fillable` to forget.
- **You deploy one file.** `scafra package` makes a container image without a shell, and there is no web server beside it.

## Start

```bash
scafra new library --kind crud
cd library
scafra dev
```

`scafra dev` starts a PostgreSQL in Docker when there is none, applies the migrations and restarts on changes. The example uses SQLite instead, so it runs without Docker.

## Data

Laravel:

<!-- code: examples/library/compare/laravel/app/Models/Book.php `class Book extends Model` -->
```php
class Book extends Model
{
    public $timestamps = false;

    protected $fillable = ['title', 'author'];
}
```

<!-- code: examples/library/compare/laravel/app/Models/Loan.php `class Loan extends Model` -->
```php
class Loan extends Model
{
    public $timestamps = false;

    protected $fillable = ['book_id', 'reader', 'due'];

    protected $attributes = ['returned' => false];

    protected function casts(): array
    {
        return ['due' => 'immutable_datetime', 'returned' => 'boolean'];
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

<!-- code: examples/library/src/books.rs `pub trait Books` -->
```rust
#[repository]
pub trait Books: Crud<Book, i64> {
    #[query("select * from books where author = :author order by title")]
    async fn by_author(&self, author: &str, page: Page) -> Result<Slice<Book>, DataError>;
}
```

<!-- code: examples/library/src/loans.rs `pub struct Loan {` -->
```rust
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
```

The struct says which columns there are, so the editor knows them. The compiler compares the queries with the migrations.

## Routes

Laravel:

<!-- code: examples/library/compare/laravel/app/Http/Controllers/BookController.php `class BookController` -->
```php
class BookController extends Controller
{
    public function index(Request $request)
    {
        $filter = $request->validate(['author' => ['required', 'string']]);

        return Book::where('author', $filter['author'])->orderBy('title')->simplePaginate(20);
    }

    public function show(Book $book)
    {
        return $book;
    }

    public function store(NewBookRequest $request)
    {
        return Book::create($request->validated());
    }
}
```

<!-- code: examples/library/compare/laravel/app/Http/Requests/NewBookRequest.php `class NewBookRequest` -->
```php
class NewBookRequest extends FormRequest
{
    public function authorize(): bool
    {
        return $this->user()->role === 'librarian';
    }

    public function rules(): array
    {
        return [
            'title' => ['required', 'string', 'max:200'],
            'author' => ['required', 'string', 'max:100'],
        ];
    }
}
```

Scafra:

<!-- code: examples/library/src/books.rs `pub struct NewBook` -->
```rust
#[derive(Debug, Serialize, Deserialize, Validate, Schema)]
pub struct NewBook {
    #[validate(length(min = 1, max = 200))]
    pub title: String,
    #[validate(length(min = 1, max = 100))]
    pub author: String,
}
```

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

The route, its rules and who may use it are at the same place. `scafra routes` lists them all.

## The service

Laravel:

<!-- code: examples/library/compare/laravel/app/Services/LoanService.php `class LoanService` -->
```php
class LoanService
{
    public function lend(Book $book, string $reader): Loan
    {
        return DB::transaction(function () use ($book, $reader) {
            if (Loan::where('book_id', $book->id)->where('returned', false)->exists()) {
                throw new BookIsOut();
            }
            $loan = Loan::create([
                'book_id' => $book->id,
                'reader' => $reader,
                'due' => now()->addDays(config('library.loan_days')),
            ]);
            BookLent::dispatch($book, $loan);

            return $loan;
        });
    }
}
```

<!-- code: examples/library/compare/laravel/app/Exceptions/BookIsOut.php `class BookIsOut` -->
```php
class BookIsOut extends Exception
{
    public function render()
    {
        return response()->json([
            'code' => 'book_is_out',
            'detail' => 'Another reader has the book.',
        ], 409);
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

`#[transactional]` is `DB::transaction` around the function.

## After the commit

Laravel:

<!-- code: examples/library/compare/laravel/app/Listeners/ConfirmLoan.php `class ConfirmLoan` -->
```php
class ConfirmLoan implements ShouldQueueAfterCommit
{
    public function handle(BookLent $event): void
    {
        Mail::to($event->loan->reader)->send(new LoanConfirmed($event->book, $event->loan));
    }
}
```

<!-- code: examples/library/compare/laravel/app/Mail/LoanConfirmed.php `class LoanConfirmed` -->
```php
class LoanConfirmed extends Mailable
{
    public function __construct(public Book $book, public Loan $loan) {}

    public function envelope(): Envelope
    {
        return new Envelope(subject: "You borrowed {$this->book->title}");
    }

    public function content(): Content
    {
        return new Content(htmlString: "Bring it back before {$this->loan->due->toDateString()}.");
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

`background` runs in this process and ends with it. Work that must survive a restart is a `#[job]`, which is like a job in the queue of Laravel.

## Every morning

Laravel:

<!-- code: examples/library/compare/laravel/app/Console/Commands/RemindReaders.php `class RemindReaders` -->
```php
class RemindReaders extends Command
{
    protected $signature = 'library:remind';

    protected $description = 'Writes to readers with late books';

    public function handle(): void
    {
        $late = Loan::where('returned', false)->where('due', '<', now())->orderBy('id');
        foreach ($late->lazy() as $loan) {
            Mail::raw(
                "Please return book {$loan->book_id}.",
                fn ($mail) => $mail->to($loan->reader)->subject('Your book is late'),
            );
        }
    }
}
```

<!-- code: examples/library/compare/laravel/routes/console.php `Schedule::command(` -->
```php
Schedule::command('library:remind')
    ->dailyAt('07:00')
    ->timezone('Europe/Copenhagen')
    ->onOneServer();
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

No cron line on the server is needed.

## A test

Laravel:

<!-- code: examples/library/compare/laravel/tests/Feature/LibraryTest.php `public function test_the_reader_gets_a_mail` -->
```php
public function test_the_reader_gets_a_mail(): void
{
    Mail::fake();
    $book = $this->add();
    $this->actingAs($this->user('ada@example.com'))->postJson("/books/{$book}/loans");
    Mail::assertSent(LoanConfirmed::class, fn ($mail) => $mail->hasTo('ada@example.com')
        && $mail->hasSubject('You borrowed Dune'));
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

Each test has a database of its own, so there is no `RefreshDatabase`, and the tests run at the same time.

## Then what

- [Move an existing application](README.md#move-an-existing-application) a route at a time.
- [The guide](../guide.md) has every feature with a short example.
- [The catalogue](../catalogue.md) lists what `scafra add` can add.
- `scafra explain SCF0101` explains an error with that code.
