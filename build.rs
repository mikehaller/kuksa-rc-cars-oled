// SPDX-License-Identifier: Apache-2.0
//! Generates the Kuksa VAL v2 gRPC client code from the vendored protos.
//!
//! Requires `protoc` on PATH (or the PROTOC env var); the aarch64 build
//! script installs `protobuf-compiler` in its Docker image.

fn main() -> Result<(), Box<dyn std::error::Error>> {
    tonic_build::configure()
        .build_server(true)
        .build_transport(false)
        .compile_protos(
            &[
                "proto/kuksa/val/v2/val.proto",
                "proto/kuksa/val/v2/types.proto",
            ],
            &["proto"],
        )?;
    println!("cargo:rerun-if-changed=proto/kuksa/val/v2/val.proto");
    println!("cargo:rerun-if-changed=proto/kuksa/val/v2/types.proto");
    println!("cargo:rerun-if-changed=proto/google/protobuf/timestamp.proto");
    Ok(())
}
