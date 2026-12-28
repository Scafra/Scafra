# scafra-messaging

Messages between services, with an outbox in the database: a message is saved
with the data that it is about, or not at all. The same code runs with Kafka,
NATS or RabbitMQ; without a broker, and in tests, messages stay in the memory of
the process.

## Use

In a Scafra project, run `scafra add messaging`, which adds the crate to
`Cargo.toml`. By hand:

```toml
[dependencies]
scafra-messaging = "2.0"
```

## Links

- [API documentation](https://docs.rs/scafra-messaging)
- [The guide](https://github.com/Scafra/Scafra/blob/main/docs/guide.md)
- [Repository](https://github.com/Scafra/Scafra)
