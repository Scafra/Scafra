package com.example.library.loans;

import org.springframework.http.HttpStatus;
import org.springframework.http.ProblemDetail;
import org.springframework.web.ErrorResponseException;

public class BookIsOutException extends ErrorResponseException {

    public BookIsOutException() {
        super(HttpStatus.CONFLICT, problem(), null);
    }

    private static ProblemDetail problem() {
        var problem = ProblemDetail.forStatusAndDetail(
                HttpStatus.CONFLICT, "Another reader has the book.");
        problem.setProperty("code", "book_is_out");
        return problem;
    }
}
