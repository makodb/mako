#!/usr/bin/env bash
# Shared storage/Raft components and the distributed runtime without Masstree.
set -euo pipefail
if [[ ! -f /.dockerenv && ! -f /run/.containerenv ]]; then
    echo 'Run this suite through ./docker_build.sh ci replication.' >&2
    exit 1
fi
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$root"
build_dir="${REPLICATION_BUILD_DIR:-$root/build_replication}"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$build_dir/cargo}"
export CARGO_BUILD_JOBS="${CI_BUILD_JOBS:-32}"
[[ "$CARGO_BUILD_JOBS" =~ ^[1-9][0-9]*$ ]] || { echo 'CI_BUILD_JOBS must be positive' >&2; exit 2; }
mkdir -p "$build_dir"
# The standalone Cargo suites exercise physical storage, locks and fsync.
# Do not inherit a RAM-backed TMPDIR for them or for the runner's disk cases.
disk=
for candidate in "${MAKO_TEST_TMPDIR:-}" "${TMPDIR:-}" "$build_dir" /var/tmp; do
    [[ -d "$candidate" && -w "$candidate" ]] || continue
    kind="$(stat -f -c %T -- "$candidate")" || continue
    [[ "$kind" == tmpfs || "$kind" == ramfs ]] && continue
    disk="$(realpath "$candidate")"
    break
done
[[ -n "$disk" ]] || { echo 'Set TMPDIR to a writable disk directory.' >&2; exit 1; }
export TMPDIR="$disk"
# Keep component qualification independent of Masstree/native storage settings.
unset MAKO_MTREE_NATIVE_INTEGRATION MAKO_MTREE_NATIVE_LIB_DIRS MAKO_MTREE_NATIVE_LIBS
common=(--locked --manifest-path "$root/crates/Cargo.toml")
# Cargo can build the same C++ library four times. The lockfiles and the
# build-dependency profiles of the runtime and component tests differ. Give
# the producer its own target so changing ROCKSDB_LIB_DIR never rebuilds it.
if [[ ! -v ROCKSDB_LIB_DIR && ! -v ROCKSDB_INCLUDE_DIR && ! -v ROCKSDB_COMPILE && ! -v ROCKSDB_STATIC ]]; then
    rocks="$(cargo build "${common[@]}" -p mako-rocksdb-store --lib --message-format=json-render-diagnostics \
        --target-dir "$CARGO_TARGET_DIR/rocksdb-producer" | python3 scripts/ci/share_rocksdb.py "$build_dir")"
    if [[ -n "$rocks" ]]; then
        export ROCKSDB_LIB_DIR="$rocks" ROCKSDB_INCLUDE_DIR="$rocks/include" ROCKSDB_STATIC=1
    fi
fi
{
    cargo test "${common[@]}" -p sto-core --no-default-features --features test-install-observer
    cargo test "${common[@]}" -p sto-core --features test-install-observer
    cargo test "${common[@]}" -p sto-core --no-default-features --features clock-test-hooks --lib clock::
    cargo test "${common[@]}" -p sto-core --features clock-test-hooks --lib clock::
    # Protocol scenarios own real SRPC workers, disk fsyncs and snapshots.
    cargo test "${common[@]}" -p mako-test-ports -p mako-rocksdb-store -p sto-rocksdb -p raft-host \
        --all-targets --features mako-rocksdb-store/test-hooks,sto-rocksdb/test-hooks,raft-host/test-hooks \
        -- --test-threads=1
    cargo test --locked --manifest-path "$root/src/cluster/Cargo.toml" -- --test-threads=1
    cargo test --locked --manifest-path "$root/src/deptran/raft/Cargo.toml" \
        -p raft-store --features rocksdb -- --test-threads=1
} 2>&1 | tee "$build_dir/components.log"

cmake -S "$root" -B "$build_dir" -G Ninja \
    -DMAKO_BUILD_PROFILE=ROCKSDB_RUNTIME -DCMAKE_BUILD_TYPE=Debug \
    -DMAKO_RUST_TARGET_DIR="$CARGO_TARGET_DIR"
cmake --build "$build_dir" --parallel "$CARGO_BUILD_JOBS" \
    --target rust_runtime_tests rocks_runtime_audit 2>&1 | tee "$build_dir/runtime.log"

# Check complete discovery again with hooks. Keep the hook-specific cases
# and the reviewed repeats, including the required session and quorum tests.
python3 scripts/run_native_rust_tests.py --manifest "$root/crates/Cargo.toml" \
    --package mako-runtime --features logging,rocksdb-engine,test-hooks --plan hooks \
    --require-case rocks_replication contract::discovery_requires_fresh_authority_and_status_expires_without_contact \
    --require-case rocks_replication contract::sessions::an_old_leader_can_apply_a_foreign_record_during_a_gateway_retry \
    --require-case rocks_replication contract::sessions::an_old_leader_can_apply_a_foreign_record_during_orphan_completion \
    --require-case rocks_replication contract::sessions::a_gateway_reservation_cannot_return_a_saved_group_reply_without_a_quorum \
    --require-case rocks_replication contract::sessions::unknown_prepare_releases_its_bytes_only_after_durable_replacement \
    --require-case rocks_replication contract::sessions::a_foreign_close_cannot_retire_a_participant_which_still_owns_rows \
    --require-case rocks_replication contract::sessions::a_leader_which_is_replaced_during_session_work_stays_usable \
    2>&1 | tee "$build_dir/runtime-hooks.log"

# Small correctness workload for the leaf executable, outside performance CI.
python3 examples/run_native.py tpcc --build "$build_dir" --engine rocksdb \
    --shards 2 --workers 2 --count 30 --seconds 30 2>&1 | tee "$build_dir/workload.log"
