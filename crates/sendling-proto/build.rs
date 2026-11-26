//! Compiles the `.proto` files under `proto/` with
//! protox, so the build needs no `protoc`.

use std::path::PathBuf;

const PROTO_ROOT: &str = "proto";

const PROTOS: &[&str] = &[
    "third_party/nearby/connections/implementation/proto/offline_wire_formats.proto",
    "third_party/nearby/sharing/proto/wire_format.proto",
    "third_party/nearby/proto/sharing_enums.proto",
    "third_party/nearby/proto/mediums/ble_frames.proto",
    "third_party/ukey2/src/main/proto/ukey.proto",
    "third_party/ukey2/src/main/proto/securegcm.proto",
    "third_party/ukey2/src/main/proto/device_to_device_messages.proto",
    "java/com/google/security/cryptauth/lib/securemessage/securemessage.proto",
];

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = PathBuf::from(PROTO_ROOT);
    let files: Vec<PathBuf> = PROTOS.iter().map(|p| root.join(p)).collect();
    for file in &files {
        println!("cargo::rerun-if-changed={}", file.display());
    }

    let descriptors = protox::compile(&files, [&root])?;
    prost_build::Config::new()
        // One file with the package tree as nested modules: the schemas
        // reference each other across packages (`super::super::…`).
        .include_file("protos.rs")
        .compile_fds(descriptors)?;
    Ok(())
}
