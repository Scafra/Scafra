# scafra-cache

Remembers the results of functions, in the process or in Redis. `#[cached]` and
`#[cache_evict]` name a cache and a key; only `Ok` is remembered, and callers
who ask for the same key at the same time wait for one calculation.

## Use

In a Scafra project, run `scafra add cache`, which adds the crate to
`Cargo.toml`. By hand:

```toml
[dependencies]
scafra-cache = "2.0"
```

## Links

- [API documentation](https://docs.rs/scafra-cache)
- [The guide](https://github.com/Scafra/Scafra/blob/main/docs/guide.md)
- [Repository](https://github.com/Scafra/Scafra)
