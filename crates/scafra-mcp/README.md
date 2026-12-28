# scafra-mcp

Lets AI agents call chosen functions of a Scafra application with the Model
Context Protocol. An agent connects to `POST /mcp` and sees only the functions
with `#[tool]`.

## Use

In a Scafra project, run `scafra add mcp`, which adds the crate to `Cargo.toml`.
By hand:

```toml
[dependencies]
scafra-mcp = "2.0"
```

## Links

- [API documentation](https://docs.rs/scafra-mcp)
- [The guide](https://github.com/Scafra/Scafra/blob/main/docs/guide.md)
- [Repository](https://github.com/Scafra/Scafra)
