# scafra-core

Framework-neutral lifecycle and application primitives for Scafra: ordered
startup, rollback and reverse shutdown, component metadata and the typed
dependency graph. It does not depend on HTTP.

## Use

Applications do not depend on this crate directly. They depend on the facade
`scafra`, which uses it, and write `use scafra::prelude::*;`. A program without
the facade can depend on it directly:

```toml
[dependencies]
scafra-core = "2.0"
```

## Links

- [API documentation](https://docs.rs/scafra-core)
- [The guide](https://github.com/Scafra/Scafra/blob/main/docs/guide.md)
- [Repository](https://github.com/Scafra/Scafra)
