using Microsoft.EntityFrameworkCore;

namespace Library;

public class Book
{
    public long Id { get; set; }
    public required string Title { get; set; }
    public required string Author { get; set; }
}

public class Loan
{
    public long Id { get; set; }
    public long BookId { get; set; }
    public required string Reader { get; set; }
    public DateTime Due { get; set; }
    public bool Returned { get; set; }
}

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
