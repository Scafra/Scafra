# Getting started

You need [Rust](https://rustup.rs) 1.94 or newer. This page makes an application
with a database and tests, and takes about ten minutes. No database server and
no Docker are needed.

## Install the command

The command `scafra` is the package `scafra-cli` on crates.io:

```bash
cargo install scafra-cli
scafra doctor        # checks the tools, and says how to fix what is missing
```

A finished command, without building it, comes from the
[GitHub release](https://github.com/Scafra/Scafra/releases/latest). On Linux and
macOS this downloads it, checks its sum and puts it in `~/.scafra/bin`:

```bash
curl -fsSL https://raw.githubusercontent.com/Scafra/Scafra/main/scripts/install.sh | sh
```

On Windows, in PowerShell:

```powershell
irm https://raw.githubusercontent.com/Scafra/Scafra/main/scripts/install.ps1 | iex
```

The applications it makes depend on the Scafra crates on crates.io, so you do not
need the source of Scafra.

## Make an application

```bash
scafra new first
cd first
scafra dev
```

`scafra dev` starts the application and starts it again when a file changes. The old
version answers until the new one is built, and whoever calls while they change place
waits a moment. In another terminal:

```bash
curl http://127.0.0.1:8080/hello/Alice
```

```text
Hello, Alice!
```

The answer comes from two files. `src/main/services/hello_service.rs` has a
service, and `src/main/controllers/hello_controller.rs` has the routes that use
it:

```rust,ignore
#[controller("/")]
pub struct HelloController {
    service: Arc<HelloService>,
}

#[routes]
impl HelloController {
    #[get("/hello/{name}")]
    pub async fn hello(&self, name: Path<String>) -> String {
        self.service.greet(&name)
    }
}
```

Scafra makes `HelloService` and `HelloController` and connects them. When
something is missing the application does not build, and the error says what to
add. Files below `src/main/` need no `mod` line.

## Keep something in a database

```bash
scafra add sqlite
scafra generate resource product name:string price:i64
```

The second command writes `src/main/product.rs` with the table, the repository,
five routes and a test, and `migrations/0001_create_products.sql`. During
development the database is a file below `target/`, and the migrations run when
the application starts:

```bash
curl http://127.0.0.1:8080/products \
  -H 'content-type: application/json' -d '{"name":"Bread","price":25}'
```

```json
{"id":1,"name":"Bread","price":25}
```

A product without a name is refused, because the type of the input has a rule for
it:

```json
{"type":"about:blank","title":"Bad Request","status":400,"code":"validation_error",
 "detail":"request validation failed",
 "errors":[{"field":"name","code":"length","message":"must have length 1 to 200"}],
 "traceId":"b0db5ac565402cfb9b21707f8e99b256"}
```

## Run the tests

```bash
scafra test
```

A test starts the application with its own database, and calls it without a
network:

```rust,ignore
#[scafra::test]
async fn hello(app: TestApp) {
    let answer = app.get("/hello/Alice").await.assert_status(200);
    assert_eq!(answer.text(), "Hello, Alice!");
}
```

## Describe the API

```bash
scafra add openapi
```

Open <http://127.0.0.1:8080/docs> to read the description and to try the routes.

## Other beginnings

| Command | Makes |
| --- | --- |
| `scafra new name` | A small web application |
| `scafra new name --kind crud` | An API with PostgreSQL, login with JWT, validation and tests |
| `scafra new name --kind crud --frontend react` | The same with pages in React, or in `vue` |
| `scafra new name --kind fullstack` | Pages with registration, login, a second factor, mail and forms |
| `scafra new name --kind monolith` | Several modules in one application |
| `scafra new name --kind service` | A small service for one task |
| `scafra new name --kind worker` | Work in the background, without a web server |
| `scafra new name --kind cli` | A command line tool |
| `scafra new name --kind extension` | A library that other applications can add |

## Next

- [The guide](guide.md) shows every feature with a short example.
- [The catalogue](catalogue.md) lists what `scafra add` can add.
- [From other frameworks](guides/README.md) has the same application in Spring
  Boot, ASP.NET Core, Laravel, Symfony and Scafra.
- `scafra explain SCF0101` explains an error code, and `scafra explain` with the
  name of a component says where it comes from and who uses it.
