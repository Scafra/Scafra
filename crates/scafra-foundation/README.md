# scafra-foundation

Shared, framework-neutral foundations of Scafra's library crates: logging,
diagnostics, startup phases, shutdown policy and authorization metadata. It is
not an application container, service locator or event registry.

## Use

Applications do not depend on this crate directly. They depend on the facade
`scafra`, which uses it, and write `use scafra::prelude::*;`.

## Links

- [API documentation](https://docs.rs/scafra-foundation)
- [The guide](https://github.com/Scafra/Scafra/blob/main/docs/guide.md)
- [Repository](https://github.com/Scafra/Scafra)
