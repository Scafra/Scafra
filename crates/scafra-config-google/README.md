# scafra-config-google

Settings of Scafra applications from Google Secret Manager, named under
`scafra.import` as `google-secret:<project>/<secret>`. The secret is JSON, and
each field is a setting. They are read once, when the application starts.

## Use

In a Scafra project, run `scafra add google`, which adds the crate to
`Cargo.toml`. By hand:

```toml
[dependencies]
scafra-config-google = "2.0"
```

## Links

- [API documentation](https://docs.rs/scafra-config-google)
- [The guide](https://github.com/Scafra/Scafra/blob/main/docs/guide.md)
- [Repository](https://github.com/Scafra/Scafra)
