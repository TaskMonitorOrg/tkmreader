// SPDX-License-Identifier: GPL-3.0-or-later

//! Build script.
//!
//! Generates Rust types from the TaskMonitor protobuf schemas vendored from
//! LibTaskMonitor v1.5.0 (`proto/*.proto`) with prost-build; they land in
//! `$OUT_DIR` and are included by `src/proto.rs`. `protoc` comes from
//! `$PROTOC` when set, else from the protoc-bin-vendored crate, so no
//! separate install is needed.
//!
//! See also: <https://docs.rs/prost-build>, <https://docs.rs/protoc-bin-vendored>.

/// Compiles the `.proto` files.
///
/// # Panics
///
/// When no `protoc` is available for the build host (set `$PROTOC`) or a
/// schema does not compile.
fn main() {
    let protos = [
        "proto/Envelope.proto",
        "proto/Collector.proto",
        "proto/Monitor.proto",
        "proto/Logger.proto",
        "proto/Types.proto",
    ];
    for p in &protos {
        println!("cargo:rerun-if-changed={p}");
    }
    println!("cargo:rerun-if-env-changed=PROTOC");
    let mut cfg = prost_build::Config::new();
    if std::env::var_os("PROTOC").is_none() {
        let protoc = protoc_bin_vendored::protoc_bin_path().expect("no vendored protoc for this host; set PROTOC");
        cfg.protoc_executable(protoc);
    }
    // google.protobuf.Any maps to prost_types::Any by default.
    cfg.compile_protos(&protos, &["proto/"])
        .expect("failed to compile TaskMonitor .proto files (is protoc installed?)");
}
