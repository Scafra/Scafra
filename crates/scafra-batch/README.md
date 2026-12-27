# scafra-batch

Large runs for Scafra applications that go on where they stopped. Rows are read
and saved in chunks, and what a chunk did is saved in the same transaction as
how far the run is.

## Use

In a Scafra project, run `scafra add batch`, which adds the crate to
`Cargo.toml`. It needs a database: add `postgres`, `mysql` or `sqlite` first. By
hand:

```toml
[dependencies]
scafra-batch = "2.0"
```

## Links

- [API documentation](https://docs.rs/scafra-batch)
- [The guide](https://github.com/Scafra/Scafra/blob/main/docs/guide.md)
- [Repository](https://github.com/Scafra/Scafra)
