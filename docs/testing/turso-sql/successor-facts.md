# Completed-reader publication facts

Completed exports now report the facts needed to check whether a new writer
could use the same data. Each participant binds its export to the confirmed
source outcome and the number of row versions that source published. Commit
uses the frozen prepared redo count; Abort uses zero. The participant exposes
neither count while physical completion remains uncertain. Duplicate completion
must agree with the saved count.

The Rocks adapter reports the export's original generation and storage epoch,
the current generation and epoch, and outstanding writer reservations. It reads
reservations before the current generation and checks the view's lifetime before
and after observation. These facts are supported by the distributed storage
profile, whose generation counts individual row publications.

The checked relation is `current = captured + own_publications`, with equal
epochs and no pending writer. The verified helper rejects arithmetic overflow.
Foreign publications invalidate this relation even when they restore previous
values. A pending writer and a changed generation produce different successful
observation states, so neither destroys the original reader. Lost authority or
an invalid reply still fails the reader through its existing lifetime rules.

The client checks every original owner using the saved endpoints and export
identities. It does not discover replacement owners or capture new snapshots.
The wire additions append tags without changing existing tags. This checkpoint
only supplies observations. It does not authorize a writer or enable SQL write
upgrades after retained completion.

## Reproductions and coverage

The physical test first failed because publication facts were unavailable. The
server test then failed because completed-export facts were unsupported. Their
failed fixtures remain at `/tmp/.tmptAkQ8H` and `/tmp/.tmpkbARfL` in the build
container. Earlier compile failures and a standalone audit invocation missing
its Verus environment are also preserved, separately from those reproductions.

Physical schedules cover a writer already reserved before observation and a
writer starting and finishing between the reservation and generation reads.
Both preserve the old snapshot. Runtime tests cover pending decisions, known
Commit and Abort, read-only completion, changed duplicate attestations, foreign
change-and-restore writes, transient reservations, and authority loss. These
focused runtime fixtures use MemoryLog. Durable two-owner successor admission
still needs its own histories when the admission API is implemented.

Protocol tests check both original owners, deadlines and export IDs, all three
observation states, lost or malformed replies, changed epochs, overflow and wire
compatibility. The upper proof gate checks the production mappings and includes
negative controls for ignoring foreign publications, accepting overflow, and
refusing every unchanged successor.

## Next work

Open the candidate through the same shared KV runtime and table scope, capture
and admit its ordinary transaction, then recheck every original export before
returning it. Failed admission must retain the old reader. Unknown candidate
cleanup must report the candidate's identity. Shared recovery ownership must
outlive the original backend handle. Then qualify retained SQL cursors across
commit, rollback and later writes.

## Qualification

All 40 physical storage tests, 46 runtime tests, 46 shared KV histories, 32 Rocks
API histories, 27 native SQL histories and seven normal CLI process histories
passed in fresh processes. The manager was rebuilt before the client histories.
Strict Clippy passed for the affected shared packages and their callers.
Formatting checks for the affected formatted files and `git diff --check`
passed. Existing compact protocol and runtime files retain their local style.

All 92 upper stages passed in 227.717 seconds under the unchanged 300-second
limit, including 204 protocol scenarios, 46 workspace tests, 30 sharding tests,
and the proof and negative-control gates. The report is
`mako-upper/upper/runs/20261129T151057-8ju0feke/report.json` under
`/var/tmp/mako-turso-sql-build`. Its 329 source inputs and the separate 277-input
qualification manifest matched after the run.

Raw logs, failed attempts, manifests and the upper report are hashed in
[successor-facts-logs.sha256](successor-facts-logs.sha256), relative to that build
directory. Turso and its twelve-patch series are unchanged. Mainline was fetched
again and remains `f5726dcfb5720d55e41345dfd86d84a00fbc9709`.

Commands ran in the build container with Rust 1.97.1:

```sh
export CARGO_TARGET_DIR=/build/mako-target CARGO_BUILD_JOBS=8
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml --package sto-rocksdb --package mako-storage-rocksdb --features sto-rocksdb/test-hooks
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml --package mako-runtime --features logging,rocksdb-engine --lib
cargo build --locked --manifest-path crates/Cargo.toml -p mako-runtime --features logging,rocksdb-engine --bin mako_manager
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml --package mako-kv --features rocksdb-engine,test-hooks --test read_histories
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml --package mako-rocksdb --features native-fixtures --test native
MAKO_SQLITE_ORACLE=/build/sqlite-oracle/sqlite3 python3 scripts/run_native_rust_tests.py --manifest sql/Cargo.toml --package mako-sql --features test-hooks --test native
python3 scripts/run_native_rust_tests.py --manifest sql/Cargo.toml --package mako-sql-cli --test process
BUILD_DIR=/build/mako-upper bash ci/upper.sh --cpus 8
cargo clippy --locked --manifest-path crates/Cargo.toml -p mako-kv -p mako-runtime -p mako-rocksdb -p mako-workloads -p sto-rocksdb -p mako-storage-api -p mako-storage-rocksdb --all-targets --features mako-runtime/replication,mako-runtime/rocksdb-engine,mako-workloads/native-storage,mako-workloads/logging,mako-rocksdb/native-fixtures,mako-kv/test-hooks --no-deps -- -D warnings
```
