# scafra-devui

Pages that show what a Scafra application does while it is developed: routes,
components, configuration, requests with their SQL, jobs and mail. They answer
only requests from this computer.

## Use

In a Scafra project, run `scafra add devui`, which selects the feature in
`Cargo.toml`. Or select the feature `devui` of the facade `scafra` yourself:

```toml
[dependencies]
scafra = { version = "2.0", default-features = false, features = ["web", "devui"] }
```

## Links

- [API documentation](https://docs.rs/scafra-devui)
- [The guide](https://github.com/Scafra/Scafra/blob/main/docs/guide.md)
- [Repository](https://github.com/Scafra/Scafra)
