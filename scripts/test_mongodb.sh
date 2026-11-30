#!/usr/bin/env bash
set -euo pipefail
if [ ! -f /.dockerenv ] && [ ! -f /run/.containerenv ]; then
  echo 'Run through scripts/mongodb_container.sh; repository tests require a container.' >&2
  exit 2
fi
cargo fmt --manifest-path crates/Cargo.toml -p mako-mongodb -p sto-rocksdb -- --check
cargo test --manifest-path crates/Cargo.toml -p mako-mongodb -p sto-rocksdb --locked
cargo clippy --manifest-path crates/Cargo.toml -p mako-mongodb -p sto-rocksdb --all-targets --locked --no-deps -- -D warnings
cargo build --manifest-path crates/Cargo.toml -p mako-mongodb --bin mako-mongodb --locked
python3 tests/mongodb/provision.py
"$CARGO_TARGET_DIR/mongo-tools/python/bin/python" tests/mongodb/integration.py
python3 tests/mongodb/report.py
