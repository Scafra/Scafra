# scafra-telemetry

Sends the logs, metrics and traces of a Scafra application to an OpenTelemetry
collector with OTLP over HTTP. Requests, database statements and jobs are part
of a trace.

## Use

In a Scafra project, run `scafra add telemetry`, which selects the feature in
`Cargo.toml`. Or select the feature `telemetry` of the facade `scafra` yourself:

```toml
[dependencies]
scafra = { version = "2.0", default-features = false, features = ["web", "telemetry"] }
```

## Links

- [API documentation](https://docs.rs/scafra-telemetry)
- [The guide](https://github.com/Scafra/Scafra/blob/main/docs/guide.md)
- [Repository](https://github.com/Scafra/Scafra)
