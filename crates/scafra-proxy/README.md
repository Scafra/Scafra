# scafra-proxy

Puts a Scafra application in front of an old system and takes over one route at
a time. Each request that no route of the application takes goes to the old
system named in `proxy.url`.

## Use

In a Scafra project, run `scafra add proxy`, which adds the crate to
`Cargo.toml`. By hand:

```toml
[dependencies]
scafra-proxy = "2.0"
```

## Links

- [API documentation](https://docs.rs/scafra-proxy)
- [The guide](https://github.com/Scafra/Scafra/blob/main/docs/guide.md)
- [Repository](https://github.com/Scafra/Scafra)
