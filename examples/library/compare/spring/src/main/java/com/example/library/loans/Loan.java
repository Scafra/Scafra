package com.example.library.loans;

import jakarta.persistence.Entity;
import jakarta.persistence.GeneratedValue;
import jakarta.persistence.GenerationType;
import jakarta.persistence.Id;
import jakarta.persistence.Table;
import java.time.Instant;

@Entity
@Table(name = "loans")
public class Loan {

    @Id
    @GeneratedValue(strategy = GenerationType.IDENTITY)
    private Long id;
    private Long bookId;
    private String reader;
    private Instant due;
    private boolean returned;

    protected Loan() {}

    public Loan(Long bookId, String reader, Instant due) {
        this.bookId = bookId;
        this.reader = reader;
        this.due = due;
    }

    public Long getId() {
        return id;
    }

    public Long getBookId() {
        return bookId;
    }

    public String getReader() {
        return reader;
    }

    public Instant getDue() {
        return due;
    }

    public boolean isReturned() {
        return returned;
    }
}
