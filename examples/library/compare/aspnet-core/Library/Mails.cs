using System.Threading.Channels;
using MailKit.Net.Smtp;
using Microsoft.Extensions.Options;
using MimeKit;

namespace Library;

public record Mail(string To, string Subject, string Text);

public interface IMailer
{
    Task SendAsync(Mail mail, CancellationToken stop);
}

public class SmtpMailer(IOptions<LibraryOptions> options) : IMailer
{
    public async Task SendAsync(Mail mail, CancellationToken stop)
    {
        var message = new MimeMessage { Subject = mail.Subject, Body = new TextPart { Text = mail.Text } };
        message.From.Add(MailboxAddress.Parse(options.Value.Sender));
        message.To.Add(MailboxAddress.Parse(mail.To));
        using var client = new SmtpClient();
        await client.ConnectAsync(options.Value.SmtpHost, cancellationToken: stop);
        await client.SendAsync(message, stop);
        await client.DisconnectAsync(true, stop);
    }
}

/// <summary>Mails that wait until a request has been answered.</summary>
public class MailQueue
{
    private readonly Channel<Mail> mails = Channel.CreateBounded<Mail>(1000);

    public ValueTask AddAsync(Mail mail) => mails.Writer.WriteAsync(mail);

    public IAsyncEnumerable<Mail> ReadAllAsync(CancellationToken stop) =>
        mails.Reader.ReadAllAsync(stop);
}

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
