# scafra-flags

Feature flags that change while a Scafra application runs. A flag has a value in
the code for everybody until a rule in the configuration, or one made while the
application runs, says something else.

## Use

In a Scafra project, run `scafra add flags`, which adds the crate to
`Cargo.toml`. By hand:

```toml
[dependencies]
scafra-flags = "2.0"
```

## Links

- [API documentation](https://docs.rs/scafra-flags)
- [The guide](https://github.com/Scafra/Scafra/blob/main/docs/guide.md)
- [Repository](https://github.com/Scafra/Scafra)
