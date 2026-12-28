# scafra-build

Build-script support for Scafra's convention-based source layout: it finds the
components, routes and migrations of an application when it is built, so files
below `src/main/` need no `mod` line.

## Use

`scafra new` adds it as a build dependency and calls it from `build.rs`:

```toml
[build-dependencies]
scafra-build = "2.0"
```

```rust,ignore
// build.rs
fn main() {
    scafra_build::track_sources();
}
```

## Links

- [API documentation](https://docs.rs/scafra-build)
- [The guide](https://github.com/Scafra/Scafra/blob/main/docs/guide.md)
- [Repository](https://github.com/Scafra/Scafra)
