# Counting distributed row publications

The distributed Rocks adapter now advances its data generation for every newly
published row version. A native batch can contain several decided transactions,
and each can update several rows. Counting the whole batch as one event hid that
difference. This change supplies accounting needed for a completed reader's later
write upgrade. It does not enable that upgrade yet.

Each version counts even when it stores the same value with a newer logical
time, or changes a key that an earlier effect in the batch also changed.
Tombstones count too. Duplicate log replay, obsolete row times and metadata-only
effects do not advance the generation. The counter and row versions share the
same atomic durable batch. Arithmetic overflow returns an error before that
batch and fences the owner through the existing failure path.

The field remains an opaque starting generation when an old database opens.
Only differences between captures within the same live storage epoch have the
new per-mutation meaning. No durable field or format version changed. The
standalone decided-command profile is unchanged. A checkpoint can replace the
physical database with a lower counter, but it changes the storage epoch and
invalidates old exported views. Equality of counters alone is not authority to
open a successor transaction.

## Reproductions

Two new tests failed before the change. Five row publications in three combined
log effects advanced the generation by one rather than five. Reopening and
replaying a two-effect batch also exposed the old one-per-batch accounting.
The second negative test stopped in its first storage-fault branch, so that run
did not exercise the later ambiguous-failure branch. Failed fixtures remain at
`/tmp/.tmpMrqzMj` and `/tmp/.tmpm7Zhh5` inside the build container.

The fixed tests cover duplicate replay, unchanged values with newer timestamps,
obsolete versions, tombstones, metadata-only decisions, a value changed and
restored within one batch, durable reopen, failure before and after the atomic
batch, and successful replay after both failures. A third test replaces storage
with a checkpoint whose counter is lower and checks that the old view refuses
reads while a new view sees the replacement rows.

## Next work

Bind the source transaction's actual publication count to each completed export
on the participant that installed it. Then expose current-generation, epoch and
pending-writer facts through the existing retained-view service. A later writer
must capture and validate its own common view and recheck every old owner before
replacing the SQL session. The original reader must remain usable when a foreign
publication prevents this upgrade. An unknown commit still requires resolution
of its original transaction ID.

## Qualification

All 39 physical storage tests passed in fresh processes, including the three new
tests. Strict storage Clippy and affected-file formatting passed. The shared KV
suite passed all 46 histories and the Rocks API suite passed all 32 histories.
The manager binary was rebuilt before the runtime histories.

All 89 bounded upper stages passed in 213.207 seconds under the unchanged
300-second limit. This includes 202 protocol scenarios, 46 workspace tests,
30 sharding tests and the proof and negative-control gates. Its 327 source
inputs matched afterward. The report is
`mako-upper/upper/runs/20261129T144352-9nt5p3zi/report.json` under
`/var/tmp/mako-turso-sql-build`.

Native Mako SQL passed all 27 histories with the changed physical engine. The
normal production SQL CLI passed its seven process histories. Turso production
code and its patch series are unchanged from the interrupt checkpoint.

All 276 frozen source inputs matched after qualification. Raw logs, both failed
runs, manifests and the bounded gate report are hashed in
[publication-count-logs.sha256](publication-count-logs.sha256), relative to
`/var/tmp/mako-turso-sql-build`. Mainline was fetched again and remains
`f5726dcfb5720d55e41345dfd86d84a00fbc9709`.

Commands ran inside the build container with Rust 1.97.1:

```sh
export CARGO_TARGET_DIR=/build/mako-target CARGO_BUILD_JOBS=8
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml --package sto-rocksdb --package mako-storage-rocksdb --features sto-rocksdb/test-hooks
cargo clippy --locked --manifest-path crates/Cargo.toml -p sto-rocksdb -p mako-storage-rocksdb --features sto-rocksdb/test-hooks --all-targets --no-deps -- -D warnings
cargo build --locked --manifest-path crates/Cargo.toml -p mako-runtime --features logging,rocksdb-engine --bin mako_manager
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml --package mako-kv --features rocksdb-engine,test-hooks --test read_histories
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml --package mako-rocksdb --features native-fixtures --test native
MAKO_SQLITE_ORACLE=/build/sqlite-oracle/sqlite3 python3 scripts/run_native_rust_tests.py --manifest sql/Cargo.toml --package mako-sql --features test-hooks --test native
python3 scripts/run_native_rust_tests.py --manifest sql/Cargo.toml --package mako-sql-cli --test process
BUILD_DIR=/build/mako-upper bash ci/upper.sh --cpus 8
```
