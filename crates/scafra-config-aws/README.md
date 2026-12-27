# scafra-config-aws

Settings of Scafra applications from AWS Secrets Manager and the Parameter
Store, named under `scafra.import` as `aws-secret:<name>` or
`aws-parameters:<path>`. They are read once, when the application starts.

## Use

In a Scafra project, run `scafra add aws`, which adds the crate to `Cargo.toml`.
By hand:

```toml
[dependencies]
scafra-config-aws = "2.0"
```

## Links

- [API documentation](https://docs.rs/scafra-config-aws)
- [The guide](https://github.com/Scafra/Scafra/blob/main/docs/guide.md)
- [Repository](https://github.com/Scafra/Scafra)
