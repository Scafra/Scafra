# scafra-security

HTTP authentication and route authorization for Scafra applications: bearer
tokens, Basic, JWT with HS256 or RSA keys from JWKS, roles and scopes. Failures
are denied, and malformed or unsupported credentials do not grant access.

## Use

In a Scafra project, run `scafra add security` or `scafra add jwks` or
`scafra add accounts`, which selects the feature in `Cargo.toml`. Or select the
feature `security`, `jwt`, `jwks` or `accounts` of the facade `scafra` yourself:

```toml
[dependencies]
scafra = { version = "2.0", default-features = false, features = ["security"] }
```

## Links

- [API documentation](https://docs.rs/scafra-security)
- [The guide](https://github.com/Scafra/Scafra/blob/main/docs/guide.md)
- [Repository](https://github.com/Scafra/Scafra)
