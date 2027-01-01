#!/usr/bin/env bash
# Keep compatibility evidence independent of both implementations.
set -euo pipefail
if [ ! -f /.dockerenv ] && [ ! -f /run/.containerenv ]; then
  echo 'Run through scripts/mongodb_container.sh. Repository tests require a container.' >&2
  exit 2
fi

case "${1:-check}" in
  compare|checkpoint|capture|record|replay|full|security|replica|replica-group|router|smoke|focused)
    echo 'This mode is retired. Use check or see docs/architecture/mongodb-8-roadmap.md.' >&2
    exit 2
    ;;
  units)
    shift
    exec python3 -B tests/mongodb/contract/rust_units.py "$@"
    ;;
  regressions)
    # Captured replies and their companion tests have their own inventory,
    # separate from the source-derived contract.
    shift
    exec python3 -B tests/mongodb/regressions.py "$@"
    ;;
  native)
    # Structural Rust checks only. Historical captured-reply tests have no
    # role in assessing conformance to a source-derived specification.
    if [ "$#" -ne 1 ]; then exit 2; fi
    args=(--manifest-path crates/Cargo.toml -p mako-mongodb)
    cargo fmt "${args[@]}" -- --check
    cargo clippy "${args[@]}" --locked --all-targets --features test-memory --no-deps -- -D warnings
    exec cargo build "${args[@]}" --bin mako-mongodb --locked
    ;;
esac
exec python3 -B tests/mongodb/contract/main.py "$@"
