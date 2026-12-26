package com.example.library.loans;

import com.example.library.LibraryProperties;
import java.time.Clock;
import java.time.LocalDate;
import java.time.ZoneOffset;
import net.javacrumbs.shedlock.spring.annotation.SchedulerLock;
import org.springframework.mail.MailSender;
import org.springframework.mail.SimpleMailMessage;
import org.springframework.scheduling.annotation.Async;
import org.springframework.scheduling.annotation.Scheduled;
import org.springframework.stereotype.Component;
import org.springframework.transaction.event.TransactionalEventListener;

@Component
class LoanMails {

    private final LoanRepository loans;
    private final MailSender mailer;
    private final Clock clock;
    private final LibraryProperties settings;

    LoanMails(LoanRepository loans, MailSender mailer, Clock clock, LibraryProperties settings) {
        this.loans = loans;
        this.mailer = mailer;
        this.clock = clock;
        this.settings = settings;
    }

    @Async
    @TransactionalEventListener
    void confirm(BookLent event) {
        var due = LocalDate.ofInstant(event.loan().getDue(), ZoneOffset.UTC);
        send(event.loan().getReader(),
                "You borrowed " + event.book().getTitle(),
                "Bring it back before " + due + ".");
    }

    @Scheduled(cron = "0 0 7 * * *", zone = "Europe/Copenhagen")
    @SchedulerLock(name = "remind")
    void remind() {
        for (var loan : loans.findByReturnedFalseAndDueBeforeOrderById(clock.instant())) {
            send(loan.getReader(),
                    "Your book is late",
                    "Please return book " + loan.getBookId() + ".");
        }
    }

    private void send(String to, String subject, String text) {
        var mail = new SimpleMailMessage();
        mail.setFrom(settings.sender());
        mail.setTo(to);
        mail.setSubject(subject);
        mail.setText(text);
        mailer.send(mail);
    }
}
