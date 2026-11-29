# Larger-value qualification

Qualified on 2026-11-28 in the configured `mako-build:merge` container with
Rust 1.97.1. The [plan](../../plans/large-values.md) and
[book](../../mako-book.md#larger-native-values) describe the implementation.
[Evidence](evidence.json) records source hashes, limits and log digests.

| Check | Result |
| --- | --- |
| Engine-free upper gate | 224 scenarios, 1,609 Verus checks and 35 semantic negative controls; 162.406 seconds on 32 CPUs |
| Native RocksDB-compatible API | 33 passed, including seven larger-value cases |
| RocksDB transaction component | 26 passed |
| Masstree transaction components | 48 passed in fresh processes |
| Runtime migration, materialization and log integration | 20 passed in fresh processes |
| Raft host and LocalLog | 40 passed in fresh processes |
| SRPC payload-byte admission | 1 passed |
| Strict Clippy, affected Rust packages and all targets | Passed |

The native API cases cover 16 MiB binary values, the old 64 KiB boundary,
near-32 MiB transactions, atomic rejection, native adoption/reopen, optional
Masstree checkpoints, process-kill recovery, three-replica leader loss and
migration with scans in both directions. Maximum-value adoption and replication
fixtures include incompressible data. The isolated protocol suite checks an
exactly 32 MiB encoded prepare and rejection of one extra byte, including
metadata in the limit. Plain user keys and values remain readable by upstream
RocksDB after shutdown.

Logs are compressed losslessly alongside this file. The [upper report](upper/report.json)
retains its original input hashes. All stage logs are compressed losslessly;
decompress them to the names referenced by the report. Final source hashes in `evidence.json` account for a test rename
and comment correction after the full runs. The renamed bootstrap test was
rerun successfully. No production code changed after qualification.

Bulk migration initially exceeded the three-second control RPC deadline.
Durable bulk verbs now allow 30 seconds; ordinary control retains three seconds.
The migration test's 40-second deadline and assertions were unchanged. A Raft
membership-during-writes test timed out in two runs concurrent with storage
tests. It passed alone and in the full 40-case Raft rerun without changing its
15-second deadline, writer rate or assertions. The failed fresh-process log
is retained as `raft-fresh.log.gz`.

These checks do not measure throughput or establish a process-wide memory cap.
Admission limits apply to specified payload queues, not retained prepared state
or the database image. Performance and sanitizer suites were not run.

Run these inside the build container with the usual native archive/link setup.
Keep Raft timing tests separate from heavy storage workloads.

```sh
bash ci/upper.sh --cpus 32
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package mako-rocksdb --features native-fixtures,masstree-engine,mako-runtime/test-hooks \
  --test native
cargo test --locked --manifest-path crates/Cargo.toml -p sto-rocksdb \
  --all-targets --features test-hooks -- --test-threads=1
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package sto-masstree --package sto-masstree-api
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package mako-runtime --features replication,rocksdb-engine,test-hooks \
  --test migration --test materialization --test log_contract --test rocks_local
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package raft-host --features test-hooks
cargo test --locked --manifest-path src/srpc/Cargo.toml -p srpc \
  --lib request_queue::byte_budget_tests -- --test-threads=1
cargo clippy --locked --manifest-path crates/Cargo.toml \
  -p mako-rocksdb -p mako-runtime -p raft-host -p sto-rocksdb -p sto-core \
  --all-targets --features mako-rocksdb/native-fixtures,mako-rocksdb/masstree-engine,mako-runtime/test-hooks,sto-rocksdb/test-hooks \
  -- -D warnings
```
