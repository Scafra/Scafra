# scafra-messaging-amqp

RabbitMQ, and other servers that speak AMQP 0.9.1, for the messages of Scafra
applications with `scafra-messaging`. Nothing else in the code changes.

## Use

In a Scafra project, run `scafra add rabbitmq`, which adds the crate to
`Cargo.toml`. By hand:

```toml
[dependencies]
scafra-messaging-amqp = "2.0"
```

## Links

- [API documentation](https://docs.rs/scafra-messaging-amqp)
- [The guide](https://github.com/Scafra/Scafra/blob/main/docs/guide.md)
- [Repository](https://github.com/Scafra/Scafra)
