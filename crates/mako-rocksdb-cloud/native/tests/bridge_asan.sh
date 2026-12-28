#!/usr/bin/env bash
# Run with the same provisioned Moto fixture as the portable integration suite.
# Native libraries supplied prebuilt (RocksDB, AWS SDK) remain uninstrumented.
set -euo pipefail
: "${AWS_SDK_ROOT:?set the AWS C++ SDK prefix}"
: "${MAKO_S3_SIM_PORT:?provision a loopback Moto server with the mako-sim bucket}"
cd "$(dirname "$0")/../../../.."
if [[ -n "${MAKO_S3_ASAN_TARGET:-}" ]]; then
    export CARGO_TARGET_DIR="$MAKO_S3_ASAN_TARGET"
else
    CARGO_TARGET_DIR="$(mktemp -d)"
    export CARGO_TARGET_DIR
    trap 'rm -rf "$CARGO_TARGET_DIR"' EXIT
fi
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-8}"
export CXX="${CXX:-clang++}" CC="${CC:-clang}"
export CXXFLAGS="-g1 -fsanitize=address -fno-omit-frame-pointer"
unset RUSTFLAGS CARGO_ENCODED_RUSTFLAGS
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS="-Zsanitizer=address -Cforce-frame-pointers=yes -Cdebuginfo=1"
export ASAN_OPTIONS="${ASAN_OPTIONS:+$ASAN_OPTIONS:}detect_leaks=1:halt_on_error=1"
export LD_LIBRARY_PATH="$AWS_SDK_ROOT/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
export AWS_EC2_METADATA_DISABLED=true NO_PROXY=127.0.0.1 no_proxy=127.0.0.1
cargo +nightly test --locked --manifest-path crates/Cargo.toml \
    --target x86_64-unknown-linux-gnu -p mako-rocksdb-cloud \
    --features s3-sim --test portable --test journal -- --test-threads=1
