# Hours and invoices: many crates, two programs

Modules that are crates, and two programs that are put together from them.

```text
apps/api ─────────┐      ┌─> invoicing ──> timesheets ──> customers
                  ├──────┤
apps/invoicer ────┘      └─> database
```

```bash
cargo test
(cd apps/api && cargo run)                   # http://127.0.0.1:8080/docs
(cd apps/invoicer && cargo run -- 2026-11)   # in another terminal
```

```bash
curl -u office:office localhost:8080/customers -H 'content-type: application/json' \
  -d '{"name":"Acme","hourly_rate_cents":120000}'
curl -u office:office localhost:8080/entries -H 'content-type: application/json' \
  -d '{"customer_id":1,"person":"Ada","day":"2026-11-03","minutes":100,"note":"Design"}'
```

| Look at | To see |
| --- | --- |
| `modules/*/src/lib.rs` | `scafra::module!()`. A program gets the components by having the crate in `Cargo.toml` |
| `modules/database` | One set of tables and one connection for all programs and tests |
| `modules/invoicing` | One transaction over the tables of two modules |
| `apps/api/src/routes.rs` | The API has types of its own, so the tables can change without it |
| `apps/invoicer` | The same components without a web server |

A module can offer services, repositories, providers and controllers. Functions
such as `#[get]`, `#[on_event]`, `#[on_start]` and `#[scheduled]` belong to a
program, so they are in `apps`. Cargo does not allow two crates to need each
other, so a circle between modules cannot be built.
