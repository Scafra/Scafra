# scafra-graphql

GraphQL for Scafra applications, with
[async-graphql](https://docs.rs/async-graphql). A component is the root of the
schema, so its fields are there in every resolver.

## Use

In a Scafra project, run `scafra add graphql`, which adds the crate to
`Cargo.toml`. By hand:

```toml
[dependencies]
scafra-graphql = "2.0"
```

## Links

- [API documentation](https://docs.rs/scafra-graphql)
- [The guide](https://github.com/Scafra/Scafra/blob/main/docs/guide.md)
- [Repository](https://github.com/Scafra/Scafra)
