# Private write admission

The first staged mutation now asks the original native transaction to remember
write admission. Admission checks that the captured read view is current, but
publishes no rows and reserves no writer lock. Native flush honors that admission
and normal per-key and range OCC still decides whether commit can succeed.

Previously the staged session checked currency before accepting private effects,
then native flush checked the whole view again. An unrelated commit between those
checks could reject an already admitted writer. Two writers can now admit against
the same view and commit disjoint changes on both shards. Conflicting point and
empty-range dependencies still abort. Rolling back every private effect leaves
the original read view eligible for read-only completion.

This applies only to an active original transaction. Upgrading a reader after
its transaction has completed still requires an equivalence contract and is not
implemented by this change. Admission does not implement IMMEDIATE or EXCLUSIVE
SQL transaction reservations.

Four new durable two-shard histories passed. The disjoint-writer test was also
run with native flush temporarily restored to the old currency check. It failed
on the second commit with `Busy: retained snapshot cannot upgrade to a writer`.
The failed log, data directory and source diff were preserved. After restoring
the fix, all 46 KV histories and three shared Rocks/KV runtime cases passed in
fresh processes. Strict KV/runtime Clippy, affected-file formatting and
`git diff --check` passed.

All 89 upper stages passed in 213.442 seconds under the unchanged 300-second
limit, including 202 distributed protocol scenarios, 44 workspace tests,
30 sharding tests, 61 protocol proof obligations and their negative controls.
Recorded source hashes matched after the run. The report is
`mako-upper/upper/runs/20261129T115958-aekeh6ni/report.json`.
Logs and the negative control remain under `/var/tmp/mako-turso-sql-build`;
their relative paths and hashes are in
[staged-admission-logs.sha256](staged-admission-logs.sha256).

Commands ran in the build container with Rust 1.97.1:

```sh
export CARGO_TARGET_DIR=/build/mako-target CARGO_BUILD_JOBS=8
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package mako-kv --features rocksdb-engine,test-hooks --test read_histories
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package mako-rocksdb --features native-fixtures --test native \
  --case shared_runtime::kv_and_rocks_share_conflicts_and_session_owned_runtime_lifetime \
  --case shared_runtime::retained_kv_view_holds_migration_until_read_only_completion \
  --case shared_runtime::retained_kv_view_refuses_to_follow_a_new_raft_leader
cargo clippy --locked --manifest-path crates/Cargo.toml -p mako-kv \
  -p mako-runtime --all-targets \
  --features mako-kv/rocksdb-engine,mako-kv/test-hooks,mako-runtime/rocksdb-engine \
  -- -D warnings
BUILD_DIR=/build/mako-upper bash ci/upper.sh --cpus 8
```

Turso sources are unchanged. Phase 3 now starts the logical SQL trees and catalog.
