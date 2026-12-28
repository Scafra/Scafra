# scafra-session

Logins in a cookie for Scafra applications. The browser has a random secret, and
the store only a fingerprint of it, so nobody who reads the store can take over
a session. Requests that change something must come from a page of the
application.

## Use

In a Scafra project, run `scafra add sessions`, which adds the crate to
`Cargo.toml`. By hand:

```toml
[dependencies]
scafra-session = "2.0"
```

## Links

- [API documentation](https://docs.rs/scafra-session)
- [The guide](https://github.com/Scafra/Scafra/blob/main/docs/guide.md)
- [Repository](https://github.com/Scafra/Scafra)
