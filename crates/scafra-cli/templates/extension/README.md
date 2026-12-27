# __NAME__

Connects [Scafra](https://github.com/Scafra/Scafra) applications to a service.

```toml
[dependencies]
__NAME__ = "0.1"
```

```rust
#[scafra::main(modules(__LIBRARY__))]
async fn main() {}

#[get("/visits/{page}")]
async fn visit(#[inject] counters: Counters, Path(page): Path<String>) -> Result<String> {
    Ok(counters.add(&page).await?.to_string())
}
```

`modules(...)` is not needed when the name of the library begins with `scafra-`.

| Setting | Meaning | Default |
|---|---|---|
| `counters.address` | Host and port of the server | a container in debug builds |
| `counters.timeout_ms` | Limit for each question | 2000 |

It fits Scafra 2.

## Work on the library

| Task | Command |
|---|---|
| Run the tests, without a server | `cargo test --workspace` |
| Try it with a real server, in a container | `cargo run -p example` |

Then open <http://127.0.0.1:8080/visits/home> and
<http://127.0.0.1:8080/_scafra>. `src/lib.rs` begins with a list of its parts.
