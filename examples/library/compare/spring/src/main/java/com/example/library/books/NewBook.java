package com.example.library.books;

import jakarta.validation.constraints.NotBlank;
import jakarta.validation.constraints.Size;

public record NewBook(
        @NotBlank @Size(max = 200) String title,
        @NotBlank @Size(max = 100) String author) {}
