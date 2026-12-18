#!/usr/bin/env bash
set -euo pipefail

usage() {
  cat <<'EOF'
Usage: scripts/test_mongodb.sh [focused FILTER | compare SUITE... | native | smoke | full]

  focused FILTER  Run matching MongoDB library tests in process, including
                  captured reference fixtures. No server or driver provisioning.
  compare SUITE   Run selected PyMongo suites against Mako and MongoDB 8.0.
                  Requires the reference server and drivers from the full suite.
  native          Run formatting, native tests, Clippy, and the server build.
  smoke           Build and run small PyMongo/Node and durable-reopen checks.
                  Requires drivers already provisioned by the full suite.
  full            Also run the live differential and driver suites (default).

Run through scripts/mongodb_container.sh. Use focused mode while editing;
reserve full mode for compatibility milestones.
EOF
}

mode=${1:-full}
case "$mode" in
  -h|--help) usage; exit 0 ;;
  focused)
    if [ "$#" -ne 2 ] || [ -z "$2" ] || [[ "$2" == -* ]]; then
      usage >&2
      exit 2
    fi
    ;;
  compare)
    if [ "$#" -lt 2 ]; then
      usage >&2
      exit 2
    fi
    ;;
  native|smoke|full)
    if [ "$#" -gt 1 ]; then
      usage >&2
      exit 2
    fi
    ;;
  *) usage >&2; exit 2 ;;
esac

if [ ! -f /.dockerenv ] && [ ! -f /run/.containerenv ]; then
  echo 'Run through scripts/mongodb_container.sh; repository tests require a container.' >&2
  exit 2
fi

if [ "$mode" = focused ]; then
  # A misspelled filter must not produce a successful zero-test run.
  output=$(mktemp)
  trap 'rm -f "$output"' EXIT
  cargo test --manifest-path crates/Cargo.toml -p mako-mongodb --lib --locked "$2" | tee "$output"
  if ! grep -Eq '^running [1-9][0-9]* tests?$' "$output"; then
    echo "No MongoDB library tests match: $2" >&2
    exit 2
  fi
  exit 0
fi

if [ "$mode" = smoke ] || [ "$mode" = compare ]; then
  cargo build --manifest-path crates/Cargo.toml -p mako-mongodb --bin mako-mongodb --locked
  if [ "$mode" = compare ]; then
    shift
    exec "$CARGO_TARGET_DIR/mongo-tools/python/bin/python" tests/mongodb/compare.py "$@"
  fi
  exec "$CARGO_TARGET_DIR/mongo-tools/python/bin/python" tests/mongodb/smoke.py
fi

cargo fmt --manifest-path crates/Cargo.toml -p mako-mongodb -p mako-mongodb-decimal -p sto-rocksdb -p mrx-rocks -- --check
cargo test --manifest-path crates/Cargo.toml -p mako-mongodb -p mako-mongodb-decimal -p sto-rocksdb -p mrx-rocks --locked
cargo test --manifest-path crates/Cargo.toml -p pcre2 --lib --locked
cargo clippy --manifest-path crates/Cargo.toml -p mako-mongodb -p mako-mongodb-decimal -p sto-rocksdb -p mrx-rocks --all-targets --locked --no-deps -- -D warnings
cargo build --manifest-path crates/Cargo.toml -p mako-mongodb --bin mako-mongodb --locked
if [ "$mode" = native ]; then
  exit 0
fi
python3 tests/mongodb/provision.py
"$CARGO_TARGET_DIR/mongo-tools/python/bin/python" tests/mongodb/integration.py
python3 tests/mongodb/report.py
