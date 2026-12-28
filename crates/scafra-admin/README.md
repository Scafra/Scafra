# scafra-admin

Pages for the people who run a Scafra application: its data, its jobs and what
else it reports, also in production. Each resource gets a list with search,
order and pages, and a form that follows the type of the entity. Users with the
role `admin` open them at `/admin`.

## Use

In a Scafra project, run `scafra add admin`, which adds the crate to
`Cargo.toml`. It needs a database: add `postgres`, `mysql` or `sqlite` first. By
hand:

```toml
[dependencies]
scafra-admin = "2.0"
```

## Links

- [API documentation](https://docs.rs/scafra-admin)
- [The guide](https://github.com/Scafra/Scafra/blob/main/docs/guide.md)
- [Repository](https://github.com/Scafra/Scafra)
