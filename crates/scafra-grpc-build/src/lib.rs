#![forbid(unsafe_code)]
#![warn(missing_docs)]
//! Turns `.proto` files into Rust. It does not need `protoc`.
//!
//! ```toml
//! [build-dependencies]
//! scafra-grpc-build = "2"
//! ```
//!
//! ```ignore
//! // build.rs
//! fn main() -> Result<(), Box<dyn std::error::Error>> {
//!     scafra_grpc_build::compile(&["proto/stock.proto"])?;
//!     Ok(())
//! }
//! ```
//!
//! Then write `tonic::include_proto!("stock.v1");` in a module, with the name of
//! the package in the file.

use std::{io, path::Path};

/// Compiles the files. What they import is found beside them.
pub fn compile<P: AsRef<Path>>(files: &[P]) -> io::Result<()> {
    let mut directories = Vec::new();
    for file in files {
        let file = file.as_ref();
        let directory = match file.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent,
            _ => Path::new("."),
        };
        if !directories.contains(&directory) {
            directories.push(directory);
        }
    }
    compile_with(files, &directories, |builder| builder)
}

/// As [`compile`] with directories for imports, and settings of
/// `tonic-prost-build`, such as `type_attribute`.
pub fn compile_with<P: AsRef<Path>, I: AsRef<Path>>(
    files: &[P],
    directories: &[I],
    settings: impl FnOnce(tonic_prost_build::Builder) -> tonic_prost_build::Builder,
) -> io::Result<()> {
    for file in files.iter().map(AsRef::as_ref) {
        println!("cargo:rerun-if-changed={}", file.display());
    }
    for directory in directories.iter().map(AsRef::as_ref) {
        println!("cargo:rerun-if-changed={}", directory.display());
    }
    let described = protox::compile(files, directories).map_err(io::Error::other)?;
    settings(tonic_prost_build::configure()).compile_fds(described)
}

pub use tonic_prost_build::Builder;
