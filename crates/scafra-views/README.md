# scafra-views

HTML pages and forms for Scafra applications. A page is a struct with a
template; the compiler checks that the template uses fields that exist, and
every value is escaped.

## Use

In a Scafra project, run `scafra add views`, which adds the crate to
`Cargo.toml`. By hand:

```toml
[dependencies]
scafra-views = "2.0"
```

## Links

- [API documentation](https://docs.rs/scafra-views)
- [The guide](https://github.com/Scafra/Scafra/blob/main/docs/guide.md)
- [Repository](https://github.com/Scafra/Scafra)
