# scafra-security-oidc

Login for Scafra applications with an account from somewhere else: Keycloak,
Entra ID, Auth0, Google and every other provider of OpenID Connect. The login is
kept in a session.

## Use

In a Scafra project, run `scafra add oidc`, which adds the crate to
`Cargo.toml`. By hand:

```toml
[dependencies]
scafra-security-oidc = "2.0"
```

## Links

- [API documentation](https://docs.rs/scafra-security-oidc)
- [The guide](https://github.com/Scafra/Scafra/blob/main/docs/guide.md)
- [Repository](https://github.com/Scafra/Scafra)
