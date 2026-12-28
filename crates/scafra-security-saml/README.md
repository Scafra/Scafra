# scafra-security-saml

Login for Scafra applications with SAML 2.0: Microsoft Entra ID, AD FS, Okta,
Shibboleth, Keycloak and the other identity providers of companies and
universities. The login is kept in a session.

## Use

In a Scafra project, run `scafra add saml`, which adds the crate to
`Cargo.toml`. By hand:

```toml
[dependencies]
scafra-security-saml = "2.0"
```

## Links

- [API documentation](https://docs.rs/scafra-security-saml)
- [The guide](https://github.com/Scafra/Scafra/blob/main/docs/guide.md)
- [Repository](https://github.com/Scafra/Scafra)
