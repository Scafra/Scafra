using System.ComponentModel.DataAnnotations;
using System.Security.Claims;
using System.Text;
using Bench;
using Microsoft.AspNetCore.Authentication.JwtBearer;
using Microsoft.AspNetCore.Http.HttpResults;
using Microsoft.IdentityModel.Tokens;
using Npgsql;

var builder = WebApplication.CreateBuilder(args);
var secret = builder.Configuration["JWT_SECRET"]!;
builder.Services.AddSingleton(NpgsqlDataSource.Create(builder.Configuration["NPGSQL"]!));
builder.Services.AddSingleton<Products>();
builder.Services.AddValidation();
builder.Services.AddRazorComponents();
builder.Services.AddAuthorization();
builder.Services.AddAuthentication(JwtBearerDefaults.AuthenticationScheme).AddJwtBearer(options =>
{
    options.MapInboundClaims = false;
    options.TokenValidationParameters = new TokenValidationParameters
    {
        ValidateIssuer = false,
        ValidateAudience = false,
        ValidAlgorithms = [SecurityAlgorithms.HmacSha256],
        IssuerSigningKey = new SymmetricSecurityKey(Encoding.UTF8.GetBytes(secret)),
        NameClaimType = "sub",
        RoleClaimType = "roles",
    };
});

var app = builder.Build();
app.UseAuthentication();
app.UseAuthorization();

app.MapGet("/json/{name}", (string name) => new Greeting($"Hello, {name}!"));
app.MapGet("/products/{id:long}", async Task<Results<Ok<Product>, NotFound>> (long id, Products products) =>
    await products.Get(id) is { } product ? TypedResults.Ok(product) : TypedResults.NotFound());
app.MapPut("/products/{id:long}/stock", async Task<Results<Ok<Product>, NotFound>> (long id, Change input, Products products) =>
    await products.Restock(id, input.Value) is { } product ? TypedResults.Ok(product) : TypedResults.NotFound());
app.MapGet("/page", async (Products products) =>
    new RazorComponentResult<ProductsPage>(new { Products = await products.First() }));
app.MapGet("/me", (ClaimsPrincipal user) => new Me(user.Identity!.Name!, user.IsInRole("editor")))
    .RequireAuthorization();

app.Run();

public record Greeting(string Message);

public record Product(long Id, string Name, long Price, long Stock);

public record Change(
    [property: System.Text.Json.Serialization.JsonPropertyName("change")][Range(-100, 100)] long Value);

public record Me(string Name, bool Editor);

public class Products(NpgsqlDataSource database)
{
    private static Product Read(NpgsqlDataReader row) =>
        new(row.GetInt64(0), row.GetString(1), row.GetInt64(2), row.GetInt64(3));

    private async Task<List<Product>> Query(string sql, params NpgsqlParameter[] values)
    {
        await using var command = database.CreateCommand(sql);
        command.Parameters.AddRange(values);
        await using var rows = await command.ExecuteReaderAsync();
        var found = new List<Product>();
        while (await rows.ReadAsync())
        {
            found.Add(Read(rows));
        }
        return found;
    }

    public async Task<Product?> Get(long id) =>
        (await Query("select id, name, price, stock from products where id = $1",
            new NpgsqlParameter<long> { TypedValue = id })).FirstOrDefault();

    public Task<List<Product>> First() =>
        Query("select id, name, price, stock from products order by id limit 20");

    public async Task<Product?> Restock(long id, long change) =>
        (await Query("update products set stock = stock + $1 where id = $2 returning id, name, price, stock",
            new NpgsqlParameter<long> { TypedValue = change }, new NpgsqlParameter<long> { TypedValue = id })).FirstOrDefault();
}
