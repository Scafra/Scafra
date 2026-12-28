# scafra-keys

Keys instead of passwords for Scafra applications. API keys are for programs: a
key belongs to a user, can do less than the user, and ends at a time. Passkeys,
with the feature `passkeys`, are for people. Both are kept in the main database
of the application.

## Use

In a Scafra project, run `scafra add api-keys` or `scafra add passkeys`, which
adds the crate to `Cargo.toml`. It needs a database: add `postgres`, `mysql` or
`sqlite` first. By hand:

```toml
[dependencies]
scafra-keys = "2.0"
```

## Links

- [API documentation](https://docs.rs/scafra-keys)
- [The guide](https://github.com/Scafra/Scafra/blob/main/docs/guide.md)
- [Repository](https://github.com/Scafra/Scafra)
