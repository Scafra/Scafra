# scafra-bootui

An optional local operations dashboard for Scafra applications. Scafra does not
install or expose it unless it is selected.

## Use

Applications do not depend on this crate directly: they select the feature
`bootui` of the facade `scafra`:

```toml
[dependencies]
scafra = { version = "2.0", default-features = false, features = ["web", "bootui"] }
```

## Links

- [API documentation](https://docs.rs/scafra-bootui)
- [The guide](https://github.com/Scafra/Scafra/blob/main/docs/guide.md)
- [Repository](https://github.com/Scafra/Scafra)
