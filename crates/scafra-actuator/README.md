# scafra-actuator

Operational endpoints for Scafra applications: health, liveness, readiness,
information and metrics. Endpoint groups are off until they are selected, health
checks belong to one application, and the endpoints can have their own bearer
token.

## Use

In a Scafra project, run `scafra add actuator`, which selects the feature in
`Cargo.toml`. Or select the feature `actuator` of the facade `scafra` yourself:

```toml
[dependencies]
scafra = { version = "2.0", default-features = false, features = ["actuator"] }
```

## Links

- [API documentation](https://docs.rs/scafra-actuator)
- [The guide](https://github.com/Scafra/Scafra/blob/main/docs/guide.md)
- [Repository](https://github.com/Scafra/Scafra)
