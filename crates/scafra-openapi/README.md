# scafra-openapi

OpenAPI 3.1 and 3.2 descriptions generated from Scafra routes and Rust types.
The description follows the argument and return types of each handler; types get
a schema with `#[derive(Schema)]`.

## Use

In a Scafra project, run `scafra add openapi`, which selects the feature in
`Cargo.toml`. Or select the feature `openapi` of the facade `scafra` yourself:

```toml
[dependencies]
scafra = { version = "2.0", default-features = false, features = ["openapi"] }
```

## Links

- [API documentation](https://docs.rs/scafra-openapi)
- [The guide](https://github.com/Scafra/Scafra/blob/main/docs/guide.md)
- [Repository](https://github.com/Scafra/Scafra)
