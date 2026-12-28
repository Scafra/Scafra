# scafra-data

Databases for Scafra applications: PostgreSQL, MySQL and SQLite. `#[repository]`
writes the SQL for the common operations, `#[query]` runs your own, and
`#[transactional]` gives several calls one outcome. It is built on SQLx.

## Use

In a Scafra project, run `scafra add postgres` or `scafra add mysql` or
`scafra add sqlite`, which selects the feature in `Cargo.toml`. Or select the
feature `postgres`, `mysql` or `sqlite` of the facade `scafra` yourself:

```toml
[dependencies]
scafra = { version = "2.0", default-features = false, features = ["web", "postgres"] }
```

## Links

- [API documentation](https://docs.rs/scafra-data)
- [The guide](https://github.com/Scafra/Scafra/blob/main/docs/guide.md)
- [Repository](https://github.com/Scafra/Scafra)
