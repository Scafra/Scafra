# scafra-jobs

Scheduled jobs for Scafra applications: `#[scheduled]` functions with cron and
time zones, fixed rates and fixed delays.

## Use

In a Scafra project, run `scafra add jobs`, which selects the feature in
`Cargo.toml`. Or select the feature `jobs` of the facade `scafra` yourself:

```toml
[dependencies]
scafra = { version = "2.0", default-features = false, features = ["web", "jobs"] }
```

## Links

- [API documentation](https://docs.rs/scafra-jobs)
- [The guide](https://github.com/Scafra/Scafra/blob/main/docs/guide.md)
- [Repository](https://github.com/Scafra/Scafra)
