# scafra-notifications

One message to a user of a Scafra application by mail, in an inbox, to a webhook
and live. The notification says which ways it can take, and the recipient
decides too.

## Use

In a Scafra project, run `scafra add notifications`, which adds the crate to
`Cargo.toml`. It needs a database: add `postgres`, `mysql` or `sqlite` first. By
hand:

```toml
[dependencies]
scafra-notifications = "2.0"
```

## Links

- [API documentation](https://docs.rs/scafra-notifications)
- [The guide](https://github.com/Scafra/Scafra/blob/main/docs/guide.md)
- [Repository](https://github.com/Scafra/Scafra)
