#!/usr/bin/env bash
set -euo pipefail

usage() {
  cat <<'EOF'
Usage: scripts/test_mongodb.sh [focused FILTER | replay FILE... | record NAME... | capture NAME... | compare SUITE... | native | smoke | security | replica | replica-group | router | checkpoint SUITE... | full]

  focused FILTER  Run matching MongoDB library tests in process, including
                  captured reference fixtures. No server or driver provisioning.
  replay FILE...  Snapshot and replay traces in memory without either server.
                  Use a name, e.g. replay tailable, or replay --all for every
                  registered trace. MAKO_MONGODB_REPLAY_JOBS sets parallelism.
  record NAME     Record stable reference traces without building or running Mako.
                  Requires the pinned reference server and drivers.
  capture NAME    Capture command or cursor cases twice on the pinned reference
                  server, then replay in memory. Requires provisioned tools.
  compare SUITE   Run selected PyMongo suites against Mako and MongoDB 8.0.
                  Requires the reference server and drivers from the full suite.
                  MAKO_MONGODB_COMPARE_JOBS sets parallelism for independent
                  suites in compare and checkpoint. Default is one server pair.
  native          Run formatting, native tests, Clippy, and the server build.
  smoke           Build and run small PyMongo/Node and durable-reopen checks.
  replica         Compare discovery, retries, transactions, historical reads,
                  concerns, index quorums, the oplog, change streams and restarts on one
                  MongoDB 8.0 member.
                  Requires drivers already provisioned by the full suite.
  replica-group   Compare three voters, secondary reads, write acknowledgments,
                  primary loss, recovery, authentication and role changes with
                  PyMongo and Node.js. Use --auth-only for the authenticated group.
  router          Compare the config server and single-shard router with MongoDB
                  8.0.38 mongos, PyMongo and Node.js, including a restart.
  security        Compare access controls, authentication, scripting settings and TLS.
                  Requires the reference server and both drivers.
  checkpoint      Run native, selected live suites, driver smoke tests and security
                  with one build. Requires the provisioned server and drivers.
  full            Also run the live differential and driver suites (default).
                  Set MAKO_MONGODB_INTEGRATION_JOBS to compare independent
                  families in separate processes. Default is one server pair.
                  For a staged parallel run, set MAKO_MONGODB_INTEGRATION_RESUME=1
                  to reuse groups with identical source, servers and Python drivers.

Run through scripts/mongodb_container.sh. Use focused mode while editing;
reserve full mode for compatibility milestones.
Set MAKO_MONGODB_FAST_TARGET_DIR on the wrapper to keep incremental library
tests in a separate local Cargo cache without debug symbols.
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
  compare|checkpoint|record|capture|replay)
    if [ "$#" -lt 2 ]; then
      usage >&2
      exit 2
    fi
    ;;
  replica-group)
    if [ "$#" -gt 2 ] || { [ "$#" -eq 2 ] && [ "$2" != --auth-only ]; }; then
      usage >&2
      exit 2
    fi
    ;;
  native|smoke|security|replica|router|full)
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

if [ "$mode" = capture ] || [ "$mode" = record ]; then
  shift
  flags=()
  if [ "$mode" = record ]; then
    flags+=(--record-only)
  fi
  exec "$CARGO_TARGET_DIR/mongo-tools/python/bin/python" tests/mongodb/capture_aggregation.py "${flags[@]}" -- "$@"
fi

if [ "$mode" = focused ] || [ "$mode" = replay ]; then
  scratch=$(mktemp -d)
  trap 'rm -rf -- "$scratch"' EXIT
  if [ "$mode" = replay ]; then
    shift
    if [ "$#" -eq 1 ] && [ "$1" = --all ]; then
      # Only these fixtures use the command/cursor replay format. Other
      # .hex files in the same directory belong to dedicated test readers.
      mapfile -t registered < <(sed -nE 's/^const [A-Z0-9_]+: \&str = "([a-z0-9_]+\.hex)";$/crates\/mako-mongodb\/tests\/fixtures\/\1/p' \
        crates/mako-mongodb/src/aggregation_replay_tests.rs)
      if [ "${#registered[@]}" -eq 0 ]; then
        echo 'No registered replay fixtures found' >&2
        exit 2
      fi
      set -- "${registered[@]}"
    fi
    if ! [[ "${MAKO_MONGODB_REPLAY_JOBS:-4}" =~ ^[1-9][0-9]*$ ]]; then
      echo 'MAKO_MONGODB_REPLAY_JOBS must be a positive integer' >&2
      exit 2
    fi
    fixtures=()
    for file in "$@"; do
      if [[ ! -e "$file" && "$file" =~ ^[a-zA-Z0-9_]+$ ]]; then
        file=crates/mako-mongodb/tests/fixtures/"$file".hex
      fi
      if [[ ! -f "$file" || ! -s "$file" || "$file" == *:* ]]; then
        echo "Invalid replay fixture: $file" >&2
        exit 2
      fi
      # An incremental build may overlap another capture or a fixture update.
      # Freeze the inputs before waiting for Cargo or dispatching any tests.
      folder="$scratch/${#fixtures[@]}"
      mkdir "$folder"
      cp --reflink=auto -- "$file" "$folder/"
      fixtures+=("$(realpath -- "$folder/${file##*/}")")
    done
    MAKO_MONGODB_REPLAY_FILES=$(IFS=:; printf '%s' "${fixtures[*]}")
    export MAKO_MONGODB_REPLAY_FILES
    filters=(-- --ignored --exact document::aggregation_replay_tests::captured_files_in_memory --nocapture)
  else
    filters=("$2")
  fi
  # A misspelled filter must not produce a successful zero-test run.
  output="$scratch/results"
  if [ -n "${MAKO_MONGODB_FAST_TARGET_DIR:-}" ]; then
    # Keep tools, traces, the server and the full suite in the primary
    # target. The capture helper also invokes this branch for replay.
    export CARGO_TARGET_DIR="$MAKO_MONGODB_FAST_TARGET_DIR"
    export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=1
  fi
  cargo test --manifest-path crates/Cargo.toml -p mako-mongodb --lib --locked "${filters[@]}" | tee "$output"
  if ! grep -Eq '^test result: ok\. [1-9][0-9]* passed' "$output"; then
    echo "No MongoDB library tests ran for: ${filters[*]}" >&2
    exit 2
  fi
  exit 0
fi

security_tests() {
  "$CARGO_TARGET_DIR/mongo-tools/python/bin/python" tests/mongodb/authorization_cases.py
  "$CARGO_TARGET_DIR/mongo-tools/python/bin/python" tests/mongodb/authentication_settings_cases.py
  "$CARGO_TARGET_DIR/mongo-tools/python/bin/python" tests/mongodb/scripting_settings_cases.py
  "$CARGO_TARGET_DIR/mongo-tools/python/bin/python" tests/mongodb/tls_cases.py
}

replica_tests() {
  "$CARGO_TARGET_DIR/mongo-tools/python/bin/python" tests/mongodb/replica.py
}

replica_group_tests() {
  "$CARGO_TARGET_DIR/mongo-tools/python/bin/python" tests/mongodb/replica_group.py "$@"
}

router_tests() {
  "$CARGO_TARGET_DIR/mongo-tools/python/bin/python" tests/mongodb/router.py
}

if [ "$mode" = smoke ] || [ "$mode" = compare ] || [ "$mode" = security ] || [ "$mode" = replica ] || [ "$mode" = replica-group ] || [ "$mode" = router ]; then
  cargo build --manifest-path crates/Cargo.toml -p mako-mongodb --bin mako-mongodb --locked
  if [ "$mode" = router ]; then
    router_tests
    exit 0
  fi
  if [ "$mode" = replica-group ]; then
    shift
    replica_group_tests "$@"
    exit 0
  fi
  if [ "$mode" = replica ]; then
    replica_tests
    exit 0
  fi
  if [ "$mode" = security ]; then
    security_tests
    exit 0
  fi
  if [ "$mode" = compare ]; then
    shift
    exec "$CARGO_TARGET_DIR/mongo-tools/python/bin/python" tests/mongodb/compare.py "$@"
  fi
  exec "$CARGO_TARGET_DIR/mongo-tools/python/bin/python" tests/mongodb/smoke.py
fi

cargo fmt --manifest-path crates/Cargo.toml -p mako-mongodb -p mako-mongodb-collation -p mako-mongodb-decimal -p sto-rocksdb -p mrx-rocks -p raft-host -- --check
cargo test --manifest-path crates/Cargo.toml -p mako-mongodb -p mako-mongodb-collation -p mako-mongodb-decimal -p sto-rocksdb -p mrx-rocks --locked
cargo test --manifest-path crates/Cargo.toml -p pcre2 --lib --locked
cargo test --manifest-path crates/Cargo.toml -p raft-host --features test-hooks --locked -- --test-threads=2
cargo clippy --manifest-path crates/Cargo.toml -p mako-mongodb -p mako-mongodb-collation -p mako-mongodb-decimal -p sto-rocksdb -p mrx-rocks -p raft-host --all-targets --locked --no-deps -- -D warnings
cargo build --manifest-path crates/Cargo.toml -p mako-mongodb --bin mako-mongodb --locked
if [ "$mode" = native ]; then
  exit 0
fi
if [ "$mode" = checkpoint ]; then
  shift
  "$CARGO_TARGET_DIR/mongo-tools/python/bin/python" tests/mongodb/compare.py -- "$@"
  "$CARGO_TARGET_DIR/mongo-tools/python/bin/python" tests/mongodb/smoke.py
  security_tests
  replica_tests
  replica_group_tests
  router_tests
  exec python3 tests/mongodb/report.py
fi
python3 tests/mongodb/provision.py
security_tests
replica_tests
replica_group_tests
router_tests
"$CARGO_TARGET_DIR/mongo-tools/python/bin/python" tests/mongodb/integration.py
python3 tests/mongodb/report.py
