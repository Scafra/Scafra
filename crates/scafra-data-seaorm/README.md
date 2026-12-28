# scafra-data-seaorm

SeaORM in Scafra applications. `Orm` has the pool, the settings and the
transactions of the application, so entities of SeaORM and a `#[repository]`
share one outcome.

## Use

In a Scafra project, run `scafra add seaorm`, which adds the crate to
`Cargo.toml`. It needs a database: add `postgres`, `mysql` or `sqlite` first. By
hand:

```toml
[dependencies]
scafra-data-seaorm = "2.0"
```

## Links

- [API documentation](https://docs.rs/scafra-data-seaorm)
- [The guide](https://github.com/Scafra/Scafra/blob/main/docs/guide.md)
- [Repository](https://github.com/Scafra/Scafra)
