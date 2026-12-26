package com.example.library.books;

import org.springframework.data.domain.Pageable;
import org.springframework.data.domain.Slice;
import org.springframework.data.jpa.repository.JpaRepository;

public interface BookRepository extends JpaRepository<Book, Long> {

    Slice<Book> findByAuthorOrderByTitle(String author, Pageable page);
}
