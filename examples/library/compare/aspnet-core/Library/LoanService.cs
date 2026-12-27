using Microsoft.EntityFrameworkCore;
using Microsoft.Extensions.Options;

namespace Library;

public class LibraryOptions
{
    public int LoanDays { get; set; } = 14;
    public required string Sender { get; set; }
    public required string SmtpHost { get; set; }
}

public class BookIsOutException() : Exception("Another reader has the book.");

public class LoanService(
    LibraryDb db,
    MailQueue mails,
    TimeProvider clock,
    IOptions<LibraryOptions> options)
{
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
}
