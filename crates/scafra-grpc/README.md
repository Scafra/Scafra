# scafra-grpc

gRPC services and clients with tonic for Scafra applications, on the same port
as the other routes. A service is a component, and a `#[router]` returns
`scafra_grpc::routes(...)`.

## Use

In a Scafra project, run `scafra add grpc`, which adds the crate to
`Cargo.toml`. Build the `.proto` files with `scafra-grpc-build` in `build.rs`.
By hand:

```toml
[dependencies]
scafra-grpc = "2.0"

[build-dependencies]
scafra-grpc-build = "2.0"
```

## Links

- [API documentation](https://docs.rs/scafra-grpc)
- [The guide](https://github.com/Scafra/Scafra/blob/main/docs/guide.md)
- [Repository](https://github.com/Scafra/Scafra)
