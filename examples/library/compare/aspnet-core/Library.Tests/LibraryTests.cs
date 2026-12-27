using System.Collections.Concurrent;
using System.Net;
using System.Net.Http.Json;
using System.Security.Claims;
using System.Text.Encodings.Web;
using System.Text.Json;
using Microsoft.AspNetCore.Authentication;
using Microsoft.AspNetCore.Hosting;
using Microsoft.AspNetCore.Mvc.Testing;
using Microsoft.AspNetCore.TestHost;
using Microsoft.Data.Sqlite;
using Microsoft.EntityFrameworkCore;
using Microsoft.Extensions.DependencyInjection;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Options;

namespace Library.Tests;

/// <summary>Signs in as the user in the header `X-User`, such as `kim librarian`.</summary>
public class TestUser(
    IOptionsMonitor<AuthenticationSchemeOptions> options, ILoggerFactory log, UrlEncoder encoder)
    : AuthenticationHandler<AuthenticationSchemeOptions>(options, log, encoder)
{
    protected override Task<AuthenticateResult> HandleAuthenticateAsync()
    {
        if (Request.Headers["X-User"].FirstOrDefault()?.Split(' ') is not [var name, .. var roles])
        {
            return Task.FromResult(AuthenticateResult.NoResult());
        }
        var claims = roles.Select(role => new Claim(ClaimTypes.Role, role))
            .Append(new Claim(ClaimTypes.Name, name));
        var user = new ClaimsPrincipal(new ClaimsIdentity(claims, "Test"));
        return Task.FromResult(AuthenticateResult.Success(new AuthenticationTicket(user, "Test")));
    }
}

public class KeptMails : IMailer
{
    public BlockingCollection<Mail> Sent { get; } = [];

    public Task SendAsync(Mail mail, CancellationToken stop)
    {
        Sent.Add(mail, stop);
        return Task.CompletedTask;
    }
}

public class LibraryApp : WebApplicationFactory<Program>
{
    private readonly SqliteConnection connection = new("Data Source=:memory:");

    public KeptMails Mails { get; } = new();

    protected override void ConfigureWebHost(IWebHostBuilder builder)
    {
        connection.Open();
        builder.ConfigureTestServices(services =>
        {
            services.AddDbContext<LibraryDb>(options => options.UseSqlite(connection));
            services.AddSingleton<IMailer>(Mails);
            services.AddAuthentication("Test")
                .AddScheme<AuthenticationSchemeOptions, TestUser>("Test", null);
        });
    }

    public async Task<HttpResponseMessage> PostAs(string? user, string path, object? body = null)
    {
        var request = new HttpRequestMessage(HttpMethod.Post, path) { Content = JsonContent.Create(body) };
        if (user is not null)
        {
            request.Headers.Add("X-User", user);
        }
        return await CreateClient().SendAsync(request);
    }

    public async Task<long> Add()
    {
        var answer = await PostAs(
            "kim@example.com librarian", "/books", new { Title = "Dune", Author = "Frank Herbert" });
        Assert.Equal(HttpStatusCode.Created, answer.StatusCode);
        return (await answer.Content.ReadFromJsonAsync<Book>())!.Id;
    }
}

public class LibraryTests
{
    [Fact]
    public async Task A_book_has_one_reader_at_a_time()
    {
        await using var app = new LibraryApp();
        var book = await app.Add();
        var lent = await app.PostAs("ada@example.com", $"/books/{book}/loans");
        Assert.Equal(HttpStatusCode.Created, lent.StatusCode);
        Assert.Equal("ada@example.com", (await lent.Content.ReadFromJsonAsync<Loan>())!.Reader);
        var refused = await app.PostAs("bo@example.com", $"/books/{book}/loans");
        Assert.Equal(HttpStatusCode.Conflict, refused.StatusCode);
        var problem = await refused.Content.ReadFromJsonAsync<JsonElement>();
        Assert.Equal("book_is_out", problem.GetProperty("code").GetString());
    }

    [Fact]
    public async Task The_reader_gets_a_mail()
    {
        await using var app = new LibraryApp();
        await app.PostAs("ada@example.com", $"/books/{await app.Add()}/loans");
        Assert.True(app.Mails.Sent.TryTake(out var mail, TimeSpan.FromSeconds(5)));
        Assert.Equal(("ada@example.com", "You borrowed Dune"), (mail.To, mail.Subject));
    }

    [Fact]
    public async Task Only_a_librarian_adds_books()
    {
        await using var app = new LibraryApp();
        var empty = new { Title = "", Author = "Nobody" };
        Assert.Equal(HttpStatusCode.Unauthorized, (await app.PostAs(null, "/books", empty)).StatusCode);
        Assert.Equal(HttpStatusCode.Forbidden, (await app.PostAs("ada@example.com", "/books", empty)).StatusCode);
        var librarian = await app.PostAs("kim@example.com librarian", "/books", empty);
        Assert.Equal(HttpStatusCode.BadRequest, librarian.StatusCode);
    }
}
