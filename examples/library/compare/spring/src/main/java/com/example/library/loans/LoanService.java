package com.example.library.loans;

import com.example.library.LibraryProperties;
import com.example.library.books.BookRepository;
import java.time.Clock;
import java.time.Duration;
import org.springframework.context.ApplicationEventPublisher;
import org.springframework.http.HttpStatus;
import org.springframework.stereotype.Service;
import org.springframework.transaction.annotation.Transactional;
import org.springframework.web.server.ResponseStatusException;

@Service
public class LoanService {

    private final BookRepository books;
    private final LoanRepository loans;
    private final ApplicationEventPublisher events;
    private final Clock clock;
    private final LibraryProperties settings;

    LoanService(
            BookRepository books,
            LoanRepository loans,
            ApplicationEventPublisher events,
            Clock clock,
            LibraryProperties settings) {
        this.books = books;
        this.loans = loans;
        this.events = events;
        this.clock = clock;
        this.settings = settings;
    }

    @Transactional
    public Loan lend(long id, String reader) {
        var book = books.findById(id)
                .orElseThrow(() -> new ResponseStatusException(HttpStatus.NOT_FOUND));
        if (loans.existsByBookIdAndReturnedFalse(id)) {
            throw new BookIsOutException();
        }
        var due = clock.instant().plus(Duration.ofDays(settings.loanDays()));
        var loan = loans.save(new Loan(id, reader, due));
        events.publishEvent(new BookLent(book, loan));
        return loan;
    }
}
