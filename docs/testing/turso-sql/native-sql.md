# First Turso-to-Mako SQL adapter

The separate `sql` Cargo workspace now connects Turso's logical sessions and
cursors to `mako-kv::StagedSession` and `mako-sql-storage`. SQL tables, indexes,
catalog records and cookies use the same Mako coordinator and physical engine
as shared KV calls. Turso opens its logical frontend over memory execution
buffers; the main-pager guards remain in force. No SQL rows are stored in a
Turso database or WAL.

Each connection begins storage lazily, materializes pending SQL savepoints in
the original transaction, and retains that view through statement rollback.
Explicit write begin calls the shared session's admission method before the
first mutation, including a zero-row UPDATE. The method publishes no effect and
does not impose an exclusive writer reservation. A stale admission reports
`BusySnapshot` and leaves the original reader usable.

Logical cursors use the frontend's `compare_record` function for index order.
They seek through bounded tree nodes and keep one current record, not a table
image. Rowid keys retain signed integer order. Separate long ordering records
avoid the native physical-key limit. A cursor fetches its current record through
the retained authority again before exposing cached content. After deletion it
keeps its key as the continuation point.

Known completion can retain the base plus this transaction's committed private
effects. A known abort discards the current effects. Unknown completion fences
the connection and exposes the original identity through `last_storage_error`.
`OpenError.storage` preserves the same information for failures during metadata
initialization or connection opening. Cleanup failures cannot overwrite a saved
uncertain/committed error with an ordinary retryable error. Resolution confirms
the original decision without replay or read-view replacement.

The adapter is synchronous. Asynchronous frontend scheduling remains separate
from the existing queued KV ownership implementation. It currently requires a
dedicated physical SQL table; enforcing namespace ownership against raw writers
is still open. Completed-view write upgrades are explicitly refused. This
checkpoint adds no Masstree snapshot capability and does not close phase 2 or
the full compatibility target.

## Native SQL histories

The fresh-process native suite passed 11 cases, comprising ten SQL histories
and its child-process entry point. The fixture uses synchronous durable Rocks
storage and two Mako participants; these SQL rows currently occupy one governed
table. It checks:

- Ordinary table/index creation, NOCASE and descending index reads, updates,
  deletion and a new SQL connection reading the same catalog and rows.
- SQL savepoints, uniqueness failure, preceding transaction effects, schema
  creation rollback and ALTER TABLE rollback.
- Two independently admitted SQL writers committing disjoint row updates.
- Multi-node logical trees, forward/reverse index scans and deletion.
- Active readers across writer commit and explicit COMMIT/ROLLBACK, including
  own committed effects while another connection's later writes remain excluded.
- Refusal of a stale zero-row UPDATE while preserving its original reader.
- Lost commit replies and uncertain initialization, with typed identity,
  original-outcome resolution and no SQL replay.
- Seven index-order/seek comparisons against pinned SQLite 3.50.4, covering
  mixed integer/float boundaries, infinities, NULLs, blobs, BINARY/NOCASE/RTRIM
  collations, duplicate values and text keys longer than 1,024 bytes.

Reopening a connection is not an engine restart. SQL-specific restart, crash,
replication and migration qualification remains required. The 873 upstream SQL
skips also remain open compatibility work.

## Explicit rollback frontend correction

The native suite found that explicit ROLLBACK ended a logical read view while
a SELECT cursor remained active. The corresponding Turso model case failed
with `logical transaction missing`. The pinned SQLite C oracle confirms that
an active reader survives a read-only ROLLBACK and excludes later commits until
that reader closes.

Patch 9 preserves the logical read state when sibling readers exist and avoids
calling rollback twice from the AutoCommit path. The shared logical completion
helper also honors its retained-read flag during rollback. The new model case
checks one rollback call and the surviving view. The patch does not remove the
existing guard against rollback with an active write statement.

The patched tree is `dfbfea16c5d36abdfb8132be883423755eb950d4` on baseline
`a574b02af3fd637a620b62525c6b62250c887654`. Fresh replay and source verification
passed. All 32 Turso logical model cases and 1,870 core cases passed; nine core
cases remain ignored as before.

The SQL workspace uses a separate lockfile derived from the Turso baseline and
enables baseline functionality with pure Rust crypto and without SimSIMD. Its
resolved shared dependency versions differ from the main Mako workspace. The
existing KV history source is therefore also compiled and run as `kv_contract`
under the SQL lockfile. The shared KV model suite passed all 30 cases, including
two explicit write-admission cases.

The initial adapter compile found an orphan-rule error from implementing the
logical trait directly for `Arc<Session>`; the local session now owns shared
state. Native SQL then exposed the rollback failure above. A test-only missing
`sto-core` dependency in the reused KV history target was corrected. A core CI
driver run completed its tests but failed after its script was edited during
execution; the fixed driver was rerun. Failed logs and native data directories
were preserved.

## Qualification

All 46 shared-KV histories passed in fresh processes under the SQL lockfile.
Strict all-target SQL Clippy, shared-KV library Clippy, affected-file formatting,
shell syntax and `git diff --check` passed. The native SQL suite was repeated
after finalizing its test-target dependencies. The ordinary native library
build also excludes the failure-injection feature.

The patched Turso corpus passed 23,360 cases with the existing 873 skips in
96.38 seconds. These are frontend regressions over Turso's standard backend;
only the native cases above exercise the new Mako SQL adapter. All 89 upper
stages passed in 226.637 seconds under the unchanged 300-second limit, including
202 distributed protocol scenarios, 46 workspace tests, 30 sharding tests,
61 protocol proof obligations and the negative controls.

The upper report is
`mako-upper/upper/runs/20261129T124424-j0qouvu1/report.json`.
The Turso runs are `runs/20261129T124148-ekPsUO` for the model,
`runs/20261129T124641-nTZP1m` for core and
`runs/20261129T124708-dQmWLD` for the corpus. All remain under
`/var/tmp/mako-turso-sql-build`. Recorded upper inputs and the adapter's source
manifest matched after qualification. Source/log hashes are in
[native-sql-logs.sha256](native-sql-logs.sha256).

Commands ran in the build container with Rust 1.97.1:

```sh
export CARGO_TARGET_DIR=/build/mako-target CARGO_BUILD_JOBS=8
export MAKO_SQLITE_ORACLE=/build/sqlite-oracle/sqlite3
python3 scripts/run_native_rust_tests.py --manifest sql/Cargo.toml \
  --package mako-sql --features test-hooks --test native
python3 scripts/run_native_rust_tests.py --manifest sql/Cargo.toml \
  --package mako-sql --features test-hooks --test kv_contract
cargo clippy --locked --manifest-path sql/Cargo.toml -p mako-sql \
  --features test-hooks --all-targets --no-deps -- -D warnings
cargo build --locked --manifest-path sql/Cargo.toml -p mako-sql --features native --lib
CARGO_TARGET_DIR=/build/target SQL_BUILD_DIR=/build bash ci/sql.sh model
CARGO_TARGET_DIR=/build/target SQL_BUILD_DIR=/build bash ci/sql.sh core
CARGO_TARGET_DIR=/build/target SQL_BUILD_DIR=/build bash ci/sql.sh conformance
BUILD_DIR=/build/mako-upper bash ci/upper.sh --cpus 8
```

`ci/sql.sh adapter` now collects the oracle, native SQL, shared-KV and strict
Clippy commands for repeatable qualification. The next implementation work is
SQL namespace enforcement, native restart and additional schema/index races.
