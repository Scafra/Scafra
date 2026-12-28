# scafra-macros

The procedural macros of Scafra, such as `#[service]`, `#[provides]`, `#[get]`,
`#[repository]` and `#[scafra::main]`. They generate small, inspectable code and
do not discover types at run time.

## Use

Applications do not depend on this crate directly. They depend on the facade
`scafra`, which uses it, and write `use scafra::prelude::*;`.

## Links

- [API documentation](https://docs.rs/scafra-macros)
- [The guide](https://github.com/Scafra/Scafra/blob/main/docs/guide.md)
- [Repository](https://github.com/Scafra/Scafra)
