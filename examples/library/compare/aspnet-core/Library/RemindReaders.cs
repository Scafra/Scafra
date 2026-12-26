using Microsoft.EntityFrameworkCore;

namespace Library;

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
