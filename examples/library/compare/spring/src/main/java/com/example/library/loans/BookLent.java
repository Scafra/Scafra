package com.example.library.loans;

import com.example.library.books.Book;

public record BookLent(Book book, Loan loan) {}
