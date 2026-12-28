# scafra-plan

The few types that both a Scafra application and the macros need, so that the
macros and the build script do not compile Tokio and the logging a second time.
Applications find these types in `scafra`, `scafra-core`, `scafra-foundation`
and `scafra-jobs`.

## Use

Applications do not depend on this crate directly. They depend on the facade
`scafra`, which uses it, and write `use scafra::prelude::*;`.

## Links

- [API documentation](https://docs.rs/scafra-plan)
- [The guide](https://github.com/Scafra/Scafra/blob/main/docs/guide.md)
- [Repository](https://github.com/Scafra/Scafra)
