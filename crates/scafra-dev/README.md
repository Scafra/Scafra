# scafra-dev

What Scafra does for a developer and never in production: containers for
services such as a database, used while developing and in tests, a page with the
errors of the last build, and a port that stays open while the next version
starts. The facade uses it in debug builds only.

## Use

Applications do not depend on this crate directly. They depend on the facade
`scafra`, which uses it, and write `use scafra::prelude::*;`.

## Links

- [API documentation](https://docs.rs/scafra-dev)
- [The guide](https://github.com/Scafra/Scafra/blob/main/docs/guide.md)
- [Repository](https://github.com/Scafra/Scafra)
