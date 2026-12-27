using System.ComponentModel.DataAnnotations;
using System.Security.Claims;
using Library;
using Microsoft.EntityFrameworkCore;

var builder = WebApplication.CreateBuilder(args);
builder.Services.AddDbContext<LibraryDb>(options =>
    options.UseSqlite(builder.Configuration.GetConnectionString("Library")));
builder.Services.Configure<LibraryOptions>(builder.Configuration.GetSection("Library"));
builder.Services.AddScoped<LoanService>();
builder.Services.AddSingleton<MailQueue>();
builder.Services.AddSingleton<IMailer, SmtpMailer>();
builder.Services.AddSingleton(TimeProvider.System);
builder.Services.AddHostedService<MailWorker>();
builder.Services.AddHostedService<RemindReaders>();
builder.Services.AddProblemDetails();
builder.Services.AddValidation();
builder.Services.AddHealthChecks();
builder.Services.AddAuthentication().AddJwtBearer();
builder.Services.AddAuthorizationBuilder()
    .AddPolicy("librarian", policy => policy.RequireRole("librarian"));

var app = builder.Build();
using (var scope = app.Services.CreateScope())
{
    scope.ServiceProvider.GetRequiredService<LibraryDb>().Database.EnsureCreated();
}
app.UseExceptionHandler();
app.UseStatusCodePages();
app.MapHealthChecks("/health");

var books = app.MapGroup("/books");

books.MapGet("", (LibraryDb db, string author, int page = 0) =>
    db.Books.Where(book => book.Author == author)
        .OrderBy(book => book.Title)
        .Skip(page * 20)
        .Take(20)
        .ToListAsync());

books.MapGet("/{id:long}", async (LibraryDb db, long id) =>
    await db.Books.FindAsync(id) is { } book ? Results.Ok(book) : Results.NotFound());

books.MapPost("", async (LibraryDb db, NewBook input) =>
{
    var book = new Book { Title = input.Title, Author = input.Author };
    db.Books.Add(book);
    await db.SaveChangesAsync();
    return Results.Created($"/books/{book.Id}", book);
}).RequireAuthorization("librarian");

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

app.Run();

public record NewBook(
    [Required, StringLength(200)] string Title,
    [Required, StringLength(100)] string Author);

public partial class Program;
