package com.example.library.loans;

import java.time.Instant;
import java.util.List;
import org.springframework.data.jpa.repository.JpaRepository;

public interface LoanRepository extends JpaRepository<Loan, Long> {

    boolean existsByBookIdAndReturnedFalse(Long bookId);

    List<Loan> findByReturnedFalseAndDueBeforeOrderById(Instant now);
}
