# Course booking: a monolith

One program and one database, with modules that the build keeps apart.

```bash
cargo run
cargo test
```

The API is at <http://127.0.0.1:8080/docs>, and the mail that would have been sent
is at <http://127.0.0.1:8080/_scafra>. The office signs in with `office` and the
password `office`.

```bash
# The office adds a course with one seat.
curl -u office:office localhost:8080/courses -H 'content-type: application/json' \
  -d '{"title":"Rust","starts_on":"2030-03-01","price_cents":850000,"seats":1}'
# Ada gets the seat, and Bob waits.
curl localhost:8080/courses/1/bookings -H 'content-type: application/json' \
  -d '{"name":"Ada","email":"ada@example.com"}'
curl localhost:8080/courses/1/bookings -H 'content-type: application/json' \
  -d '{"name":"Bob","email":"bob@example.com"}'
# Ada has an invoice.
curl -u office:office localhost:8080/invoices
```

```text
letters ──> invoicing ──> bookings ──> courses
```

| Look at | To see |
| --- | --- |
| `src/bookings/desk.rs` | A seat, a booking and an invoice that are saved together, although `bookings` does not know that there are invoices |
| `src/invoicing/ledger.rs` | A listener in the transaction of another module, and a job that runs each morning |
| `src/letters.rs` | Mail that is written after the commit |
| `src/bookings.rs` | `boundary!()`. Another module that uses `bookings::desk` stops the build |
| `src/tests.rs` | An invoice that fails and undoes the booking, and a test against circles between modules |

`scafra db seed` adds three courses. `scafra explain modules` shows who uses whom.
