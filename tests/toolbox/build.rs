fn main() -> Result<(), Box<dyn std::error::Error>> {
    scafra_grpc_build::compile(&["proto/shelf.proto"])?;
    Ok(())
}
