# Scafra for people who know ASP.NET Core

This guide builds one application twice: in .NET 10, and in Scafra. Readers borrow books, one reader at a time, get a mail, and hear from the library when a book is late. Both have a database, migrations, validation, roles, a health check and the same three tests.

The complete code is in [`examples/library`](../../examples/library) and [`examples/library/compare/aspnet-core`](../../examples/library/compare/aspnet-core). The blocks below are copied from there, so all of it has run.

## The words

| ASP.NET Core | Scafra |
|---|---|
| `WebApplication.CreateBuilder` | `#[scafra::main]` |
| `AddScoped<T>`, `AddSingleton<T>` | `#[service]`, found by itself |
| `AddTransient<T>` | `#[service(scope = transient)]` |
| Keyed services | `#[qualifier(Primary)]`, where `Primary` is a type |
| `IOptions<T>`, `appsettings.json` | `Settings<T>`, `application.yaml` |
| Minimal APIs, `MapGet` | A function with `#[get]` |
| Controllers | `#[controller]` and `#[routes]` |
| Middleware | `#[layer(...)]`, or `#[scafra::main(layer = ...)]` |
| Data annotations | `#[derive(Validate)]` and `Valid<...>` |
| `Results.Problem` | `#[derive(Problem)]` |
| EF Core `DbSet<T>` | `trait Books: Crud<Book, i64>` |
| LINQ | SQL in `#[query]`, checked by the compiler, or `Search` |
| EF Core migrations | `migrations/`, and `scafra db migrate` |
| `BackgroundService` | `Tasks::supervise` |
| Hangfire, Quartz | `#[job]`, `#[scheduled]` |
| MediatR notifications | `#[on_event]` |
| Policies, `RequireAuthorization` | `#[roles]`, `#[scopes]`, `#[authorize(...)]` |
| `TimeProvider` | `Clock`, and `app.advance(...)` in tests |
| Health checks, Aspire | `actuator`, OpenTelemetry and `scafra package` |
| `WebApplicationFactory` | `#[scafra::test]`, `TestApp` |
| `factory.Services.GetRequiredService<T>()` | an argument of the test: `orders: Arc<dyn Orders>` |
| YARP | `scafra-proxy` |
| `dotnet watch` | `scafra dev` |

## What is different

- **Nothing is registered.** The build finds the components and checks the lifetimes. A singleton that takes a request component is an error from the compiler.
- **There is no change tracker.** An entity is a plain value, and it is saved when you call `insert` or `update`.
- **Work after the commit is built in.** `#[on_event(after_commit, background)]` does what the queue and the `BackgroundService` do in the C# code, and an error in it is logged and counted.
- **Every route is closed** when `security.enabled` is true. In ASP.NET Core a route without `RequireAuthorization` is open.
- **`null` does not exist.** What can be missing is an `Option`, and the compiler asks what you do about it.

## Start

```bash
scafra new library --kind crud
cd library
scafra dev
```

`scafra dev` starts a PostgreSQL in Docker when there is none, applies the migrations and restarts on changes. The example uses SQLite instead, so it runs without Docker.

## Data

ASP.NET Core:

<!-- code: examples/library/compare/aspnet-core/Library/Data.cs `public class Book` -->
```csharp
public class Book
{
    public long Id { get; set; }
    public required string Title { get; set; }
    public required string Author { get; set; }
}
```

<!-- code: examples/library/compare/aspnet-core/Library/Data.cs `public class LibraryDb` -->
```csharp
public class LibraryDb(DbContextOptions<LibraryDb> options) : DbContext(options)
{
    public DbSet<Book> Books => Set<Book>();
    public DbSet<Loan> Loans => Set<Loan>();

    protected override void OnModelCreating(ModelBuilder model)
    {
        model.Entity<Book>(book =>
        {
            book.Property(b => b.Title).HasMaxLength(200);
            book.Property(b => b.Author).HasMaxLength(100);
            book.HasIndex(b => b.Author);
        });
        model.Entity<Loan>(loan =>
        {
            loan.HasOne<Book>().WithMany().HasForeignKey(l => l.BookId);
            loan.HasIndex(l => l.BookId).IsUnique().HasFilter("not Returned");
        });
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

Lengths and indexes are in the migration, and the compiler checks the queries against it.

## Routes

ASP.NET Core:

<!-- code: examples/library/compare/aspnet-core/Library/Program.cs `books.MapGet("/{id:long}"` -->
```csharp
books.MapGet("/{id:long}", async (LibraryDb db, long id) =>
    await db.Books.FindAsync(id) is { } book ? Results.Ok(book) : Results.NotFound());
```

<!-- code: examples/library/compare/aspnet-core/Library/Program.cs `books.MapPost("", ` -->
```csharp
books.MapPost("", async (LibraryDb db, NewBook input) =>
{
    var book = new Book { Title = input.Title, Author = input.Author };
    db.Books.Add(book);
    await db.SaveChangesAsync();
    return Results.Created($"/books/{book.Id}", book);
}).RequireAuthorization("librarian");
```

<!-- code: examples/library/compare/aspnet-core/Library/Program.cs `books.MapPost("/{id:long}/loans"` -->
```csharp
books.MapPost("/{id:long}/loans", async (LoanService loans, ClaimsPrincipal user, long id) =>
{
    try
    {
        var loan = await loans.LendAsync(id, user.Identity!.Name!);
        return loan is null ? Results.NotFound() : Results.Json(loan, statusCode: 201);
    }
    catch (BookIsOutException error)
    {
        return Results.Problem(
            error.Message,
            statusCode: 409,
            extensions: new Dictionary<string, object?> { ["code"] = "book_is_out" });
    }
}).RequireAuthorization();
```

Scafra:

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

The status 201, the 404 and the 409 come from the types of the answer. That is also how they get into the OpenAPI document.

## The service

ASP.NET Core:

<!-- code: examples/library/compare/aspnet-core/Library/LoanService.cs `public async Task<Loan?> LendAsync` -->
```csharp
/// <summary>Null when there is no such book.</summary>
public async Task<Loan?> LendAsync(long id, string reader)
{
    await using var transaction = await db.Database.BeginTransactionAsync();
    var book = await db.Books.FindAsync(id);
    if (book is null)
    {
        return null;
    }
    if (await db.Loans.AnyAsync(loan => loan.BookId == id && !loan.Returned))
    {
        throw new BookIsOutException();
    }
    var due = clock.GetUtcNow().UtcDateTime.AddDays(options.Value.LoanDays);
    var loan = new Loan { BookId = id, Reader = reader, Due = due };
    db.Loans.Add(loan);
    await db.SaveChangesAsync();
    await transaction.CommitAsync();
    await mails.AddAsync(new Mail(
        reader, $"You borrowed {book.Title}", $"Bring it back before {due:yyyy-MM-dd}."));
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

`#[transactional]` commits when the function answers `Ok`, and rolls back otherwise, also when the client goes away.

## After the commit

ASP.NET Core:

<!-- code: examples/library/compare/aspnet-core/Library/Mails.cs `public class MailWorker` -->
```csharp
public class MailWorker(MailQueue queue, IMailer mailer, ILogger<MailWorker> log) : BackgroundService
{
    protected override async Task ExecuteAsync(CancellationToken stop)
    {
        await foreach (var mail in queue.ReadAllAsync(stop))
        {
            try
            {
                await mailer.SendAsync(mail, stop);
            }
            catch (Exception error) when (error is not OperationCanceledException)
            {
                log.LogError(error, "A mail was not sent");
            }
        }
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

`scafra-mail` sends with SMTP, and keeps the mails in development and in tests.

## Every morning

ASP.NET Core:

<!-- code: examples/library/compare/aspnet-core/Library/RemindReaders.cs `public class RemindReaders` -->
```csharp
/// <summary>Every morning at seven. Every instance does it: a lock needs another library.</summary>
public class RemindReaders(IServiceScopeFactory scopes, MailQueue mails, TimeProvider clock)
    : BackgroundService
{
    private static readonly TimeZoneInfo Zone =
        TimeZoneInfo.FindSystemTimeZoneById("Europe/Copenhagen");

    protected override async Task ExecuteAsync(CancellationToken stop)
    {
        while (!stop.IsCancellationRequested)
        {
            var now = TimeZoneInfo.ConvertTime(clock.GetUtcNow(), Zone);
            var next = now.Date.AddHours(now.Hour < 7 ? 7 : 31);
            await Task.Delay(TimeZoneInfo.ConvertTimeToUtc(next, Zone) - now.UtcDateTime, clock, stop);
            await RemindAsync(stop);
        }
    }

    private async Task RemindAsync(CancellationToken stop)
    {
        await using var scope = scopes.CreateAsyncScope();
        var db = scope.ServiceProvider.GetRequiredService<LibraryDb>();
        var today = clock.GetUtcNow().UtcDateTime;
        var late = db.Loans.Where(loan => !loan.Returned && loan.Due < today).OrderBy(l => l.Id);
        await foreach (var loan in late.AsAsyncEnumerable().WithCancellation(stop))
        {
            await mails.AddAsync(new Mail(
                loan.Reader, "Your book is late", $"Please return book {loan.BookId}."));
        }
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

With `lock`, one instance does it. The C# code above has no lock, so every instance writes to the readers.

## A test

ASP.NET Core:

<!-- code: examples/library/compare/aspnet-core/Library.Tests/LibraryTests.cs `public async Task The_reader_gets_a_mail` -->
```csharp
[Fact]
public async Task The_reader_gets_a_mail()
{
    await using var app = new LibraryApp();
    await app.PostAs("ada@example.com", $"/books/{await app.Add()}/loans");
    Assert.True(app.Mails.Sent.TryTake(out var mail, TimeSpan.FromSeconds(5)));
    Assert.Equal(("ada@example.com", "You borrowed Dune"), (mail.To, mail.Subject));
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

The C# test also needs the class `LibraryApp` and an authentication handler for its users, which are in the example.

## Then what

- [Move an existing application](README.md#move-an-existing-application) a route at a time.
- [The guide](../guide.md) has every feature with a short example.
- [The catalogue](../catalogue.md) lists what `scafra add` can add.
- `scafra explain SCF0101` explains an error with that code.
