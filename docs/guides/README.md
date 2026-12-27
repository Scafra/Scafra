# Guides for people from other frameworks

Each guide builds the same application in the framework that you know and in
Scafra, side by side:

- [Spring Boot](from-spring.md)
- [ASP.NET Core](from-aspnet-core.md)
- [Laravel](from-laravel.md)
- [Symfony](from-symfony.md)

The application is a library. Anyone can look up books, a librarian adds them, and
a user that is signed in borrows one. A book has one reader at a time. The reader
gets a mail when the loan is saved, and another one when it is late.

All five have been run, and they pass the same three tests. This is what somebody
has to write, without empty lines, comments and files that a tool makes. Count
again with `python3 scripts/count-guides.py`:

| | Code | Tests | Files |
|---|---:|---:|---:|
| Scafra | 200 | 58 | 9 |
| ASP.NET Core | 218 | 107 | 7 |
| Laravel | 236 | 53 | 17 |
| Spring Boot | 349 | 63 | 17 |
| Symfony | 370 | 52 | 19 |

The numbers are for this small application. They say little about a large one,
and an experienced team can write any of them shorter.

## Read a little Rust first

You need less of it than you may think. A component is behind an `Arc`, values
move into a function unless it borrows them with `&`, and `?` returns an error to
the caller. The [Rust book](https://doc.rust-lang.org/book/) has the rest, and
chapters 1 to 6, 9 and 10 are enough to begin.

## Move an existing application

You do not have to do it at once.

1. **Keep the database.** `scafra db import` reads it and writes entities and
   repositories. See [Databases](../guide.md#databases).
2. **Keep the API.** `scafra generate from-openapi old.json` writes routes and
   types from the document of the old application.
3. **Put Scafra in front.** `scafra add proxy` sends every route that you have not
   written yet to the old application, with the user and the trace. Move one route,
   deploy, and take the next. See
   [In front of an old system](../guide.md#in-front-of-an-old-system).
4. **Keep the passwords.** `Passwords` checks hashes from bcrypt and PBKDF2, and
   makes a new hash with Argon2id at the next login.
