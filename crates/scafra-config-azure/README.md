# scafra-config-azure

Settings of Scafra applications from Azure Key Vault, named under
`scafra.import` as `azure-secrets:<vault>`. Every enabled secret of the vault is
a setting; `data--url` is the setting `data.url`.

## Use

In a Scafra project, run `scafra add azure`, which adds the crate to
`Cargo.toml`. By hand:

```toml
[dependencies]
scafra-config-azure = "2.0"
```

## Links

- [API documentation](https://docs.rs/scafra-config-azure)
- [The guide](https://github.com/Scafra/Scafra/blob/main/docs/guide.md)
- [Repository](https://github.com/Scafra/Scafra)
