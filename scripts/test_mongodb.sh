#!/usr/bin/env bash
set -euo pipefail
if [ ! -f /.dockerenv ] && [ ! -f /run/.containerenv ]; then
  echo 'Run through scripts/mongodb_container.sh; repository tests require a container.' >&2
  exit 2
fi
cargo fmt --manifest-path crates/Cargo.toml -p mako-mongodb -p mako-mongodb-decimal -p sto-rocksdb -p mrx-rocks -- --check
cargo test --manifest-path crates/Cargo.toml -p mako-mongodb -p mako-mongodb-decimal -p sto-rocksdb -p mrx-rocks --locked
cargo test --manifest-path crates/Cargo.toml -p pcre2 --lib --locked
cargo clippy --manifest-path crates/Cargo.toml -p mako-mongodb -p mako-mongodb-decimal -p sto-rocksdb -p mrx-rocks --all-targets --locked --no-deps -- -D warnings
cargo build --manifest-path crates/Cargo.toml -p mako-mongodb --bin mako-mongodb --locked
python3 tests/mongodb/provision.py
"$CARGO_TARGET_DIR/mongo-tools/python/bin/python" tests/mongodb/integration.py
python3 tests/mongodb/report.py
