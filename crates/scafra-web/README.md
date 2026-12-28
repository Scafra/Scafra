# scafra-web

The Axum and Tokio integration of Scafra: plain HTTP, JSON, tracing, request
limits and graceful shutdown, with security, JWT, JWKS and operational endpoints
as features. Routes that need authorization are rejected when security is absent
or disabled.

## Use

Applications do not depend on this crate directly: they select the feature `web`
of the facade `scafra`:

```toml
[dependencies]
scafra = { version = "2.0", default-features = false, features = ["web"] }
```

## Links

- [API documentation](https://docs.rs/scafra-web)
- [The guide](https://github.com/Scafra/Scafra/blob/main/docs/guide.md)
- [Repository](https://github.com/Scafra/Scafra)
