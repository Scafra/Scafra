# scafra-scheduler

Configurable scheduled tasks for Scafra applications, owned by one application.
Runs of one task never overlap. The scheduler is local to the process; for cron,
time zones and one instance at a time, use `jobs`.

## Use

Applications do not depend on this crate directly: they select the feature
`scheduler` of the facade `scafra`:

```toml
[dependencies]
scafra = { version = "2.0", default-features = false, features = ["scheduler"] }
```

## Links

- [API documentation](https://docs.rs/scafra-scheduler)
- [The guide](https://github.com/Scafra/Scafra/blob/main/docs/guide.md)
- [Repository](https://github.com/Scafra/Scafra)
