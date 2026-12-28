# scafra-config-vault

Settings of Scafra applications from HashiCorp Vault and OpenBao, named under
`scafra.import` as `vault:<path>`. Each field of the secret is a setting. They
are read once, when the application starts.

## Use

In a Scafra project, run `scafra add vault`, which adds the crate to
`Cargo.toml`. By hand:

```toml
[dependencies]
scafra-config-vault = "2.0"
```

## Links

- [API documentation](https://docs.rs/scafra-config-vault)
- [The guide](https://github.com/Scafra/Scafra/blob/main/docs/guide.md)
- [Repository](https://github.com/Scafra/Scafra)
