# Nordhus: a webshop

Products, search, basket, checkout, payment, mail, and pages for the staff.

```bash
cargo run
cargo test
```

| Where | What |
| --- | --- |
| <http://127.0.0.1:8080> | The shop |
| <http://127.0.0.1:8080/staff> | Orders and products. Sign in with `staff@example.com` and `a nordhus password` |
| <http://127.0.0.1:8080/_scafra> | The mail that would have been sent |

| File | What it has |
| --- | --- |
| `src/catalog.rs` | Products, categories and search |
| `src/basket.rs` | The basket in the session, and what it costs |
| `src/checkout.rs` | From a basket to an order. Unpaid orders give their products back after half an hour |
| `src/payments.rs` | What the shop needs from a provider of payments, and one for tests |
| `src/orders.rs` | Orders, and the steps they go through |
| `src/staff.rs` | Login, sending orders and changing products |
| `templates/`, `static/` | HTML, CSS and pictures. A wrong name in a template stops the build |

Things that are easy to get wrong, and have a test here: two people want the last
one, a price changes while somebody is at the checkout, a payment comes twice or
too late, and the staff saves a form after something was sold.

## Your own shop

- Delete `migrations/0002_example_products.sql` and `static/products`, before the
  first start.
- **Write a provider of payments.** Only a pretend one is included, and the shop
  does not start in production with it. `src/payments.rs` says how.
- Pictures are files in `static/products`. There is no upload yet.
- The staff cannot pay money back or invite colleagues from the pages.
- `application-production.yaml` lists what has to be set.
