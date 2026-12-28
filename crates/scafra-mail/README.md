# scafra-mail

Mail for Scafra applications through an SMTP server. Without an address, mail is
kept and not sent: the Dev UI shows it, and a test finds it in the `Outbox`. An
application for production does not start without one.

## Use

In a Scafra project, run `scafra add mail`, which adds the crate to
`Cargo.toml`. By hand:

```toml
[dependencies]
scafra-mail = "2.0"
```

## Links

- [API documentation](https://docs.rs/scafra-mail)
- [The guide](https://github.com/Scafra/Scafra/blob/main/docs/guide.md)
- [Repository](https://github.com/Scafra/Scafra)
