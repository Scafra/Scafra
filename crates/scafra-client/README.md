# scafra-client

Clients for other HTTP services, written as a trait with the same attributes and
types as a controller. Take the client as `Arc<dyn Payments>`, and say in the
configuration under `clients` where the service is.

## Use

In a Scafra project, run `scafra add client`, which adds the crate to
`Cargo.toml`. By hand:

```toml
[dependencies]
scafra-client = "2.0"
```

## Links

- [API documentation](https://docs.rs/scafra-client)
- [The guide](https://github.com/Scafra/Scafra/blob/main/docs/guide.md)
- [Repository](https://github.com/Scafra/Scafra)
