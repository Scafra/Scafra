# For AI agents

This is an application with [Scafra](https://github.com/Scafra/Scafra), a framework
for Rust. Its documentation for you starts at
<https://github.com/Scafra/Scafra/blob/main/docs/llms.txt>, and
`cargo doc --open` has every type in the version that is used here.

## Commands

| Command | |
| --- | --- |
| `cargo check` | finds missing components, double routes and wrong SQL too |
| `cargo test` | starts the application in memory, with a database for each test |
| `scafra explain SCF0101` | what an error of the framework means, and how to fix it |
| `scafra dev`, then `/_scafra` | the routes, components, settings and SQL of the application while it runs |
| `scafra add <part>` | adds a login, mail, jobs, a cache and more. `scafra add --help` lists them |
| `scafra generate resource product name:string price:i64` | a table with its routes and tests |
| `scafra expand` | the code that `#[scafra::main]` writes to connect the components |

## How the code is written

- `use scafra::prelude::*;` has what most files need.
- Files below `src/` are found by themselves when `main.rs` or another module
  names them. Nothing is registered by hand.
- A component is a struct with `#[service]`. What it needs are its fields:
  `Arc<OtherService>` or `Arc<dyn Trait>`. Never make one with `new` in a handler.
- A route is a function with `#[get("/orders/{id}")]`. Its arguments are
  components and what the request has: `Path`, `Query`, `Valid<Json<T>>`,
  `CurrentUser`. It returns `Result<Json<T>>`.
- A repository is a trait with `#[repository]` over `Crud<Entity, Id>`. Its own
  SQL is in `#[query("select ... where name = :name")]`. Never put a value into
  the text of a statement.
- Several changes with one outcome: `#[transactional]` on the function of the service.
- An error of the application is an enum with `#[derive(Problem)]`, and `?`
  turns it into an answer. Do not `unwrap` what can fail.
- Settings are in `application.yaml`, and typed with `#[derive(Config)]`. Secrets
  are never in a file: `SCAFRA_DATA_URL` sets `data.url`.
- Tables change with a new file in `migrations/`. Never change one that exists.

## Before you are done

1. `cargo fmt`, `cargo clippy --all-targets -- -D warnings` and `cargo test`.
2. Each new route has a test with `#[scafra::test]`: that it works, and that
   somebody without the right to it gets 401 or 403.
3. A route is `#[public]` only when everybody may use it.
