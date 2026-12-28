# scafra-grpc-build

Turns `.proto` files into Rust for `scafra-grpc`, without `protoc`.

## Use

Add it as a build dependency and call it from `build.rs`, then write
`tonic::include_proto!("stock.v1");` in a module:

```toml
[build-dependencies]
scafra-grpc-build = "2.0"
```

```rust,ignore
// build.rs
fn main() -> Result<(), Box<dyn std::error::Error>> {
    scafra_grpc_build::compile(&["proto/stock.proto"])?;
    Ok(())
}
```

## Links

- [API documentation](https://docs.rs/scafra-grpc-build)
- [The guide](https://github.com/Scafra/Scafra/blob/main/docs/guide.md)
- [Repository](https://github.com/Scafra/Scafra)
