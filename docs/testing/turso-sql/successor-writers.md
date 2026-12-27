# Writers after retained completion

A completed reader can now open a new writer through the shared KV interface.
The SQL adapter uses this path when a connection still has an open read cursor
after COMMIT or ROLLBACK. The candidate receives a new transaction identity,
captures its own certified view, and obtains ordinary write admission. Every
original export must still report exactly its starting generation plus the
source's confirmed publications before the candidate can return.

The source finishes before candidate capture. The final checks happen after
capture and admission. Together, these establish that the candidate's base
contains the old base plus the source's committed effects, with no intervening
foreign publications. Later changes face normal OCC dependency validation.
Concurrent disjoint writers remain supported. The upgrade does not acquire a
database-wide writer reservation.

Foreign publications return Busy through KV and BUSY_SNAPSHOT through SQL.
They include changes that restore an earlier value. Pending reservations and
temporary capture contention return TryAgain through KV and ordinary BUSY
through SQL. Both preserve the old reader. A lost source outcome cannot open a
successor, even after later resolution confirms its commit.

The new attempt owns its savepoints, allocations, cursors and uncertain
outcomes. The staged adapter does not copy the old committed overlay, since the
candidate's base already contains those effects. Old bounded KV cursor tokens
and savepoints are invalid in the new attempt. SQL cursor positions have a
separate lifetime and continue through the session replacement. SQL savepoints
opened after the earlier terminal receive fresh native marks before replacement.
Failure during this setup leaves the old SQL source in place.

Candidate cleanup reports the candidate's identity if its outcome is unknown.
It must not overwrite that identity with the old source's identity. An unknown
SQL successor commit fences the connection; resolution never replays its body
or reactivates the old cursor. Runtime sessions and retained readers now share
ownership of the cleanup worker, so recovery continues after the original
backend handle is dropped. Successors use the original runtime and SQL table
scope.

## Reproductions and focused histories

The first durable successor case failed with the explicit unsupported result.
Its fixture remains at
`/tmp/mako-kv-history-801939-1795965785018802234` inside the build container.
The SQL cursor matrix independently reproduced the old unsupported-upgrade
error at `/tmp/mako-kv-history-805580-1795966227428401747`.

The durable two-owner cases cover commit, abort, read-only completion, writes
undone before commit, missing-key deletes, changes on only one owner, repeated
successors, old savepoints and cursor tokens, foreign point/range/ABA writes,
concurrent disjoint writers and OCC conflicts. Controlled pauses place foreign
writes before capture and after candidate admission. Other schedules cover a
pending remote writer, a writer starting between the initial check and capture,
lost source and successor commit replies, owner loss during candidate cleanup,
SQL table scope, and automatic cleanup after dropping the backend.

Two bounded model cases check that a successor does not restage the old overlay
and that capture-cleanup uncertainty keeps the new identity. These join the
existing savepoint, retained-reader and queued-command histories.

One failed native test initially expected an effect-free candidate abort to
create a durable journal registration. That is not the transaction contract.
The corrected test requires the joined lane to be reusable and preserves the
original snapshot after rejection. The failed fixture remains at
`/tmp/mako-kv-history-803100-1795965978513828775`. Earlier test compile failures
remain in the raw logs as well.

## SQLite comparison

The pinned SQLite 3.50.4 C oracle passes 29 schedules. Twenty-four combine
COMMIT/ROLLBACK, a read-only or writing source, implicit or explicit successors,
and table/index/sort cursors. Four check stale upgrades after a foreign change
or change-and-restore. One covers repeated schema creation and invalidation of
an old cursor after schema rollback in a successor.

Native Mako SQL passes the same schedules. Table and index cursors observe later
same-connection changes. Rows already copied into a sort buffer retain their
old values. Named savepoints opened before the successor's first write undo its
effects. A separate Mako history resolves a lost successor commit reply, writes
a later value from another connection, and confirms that repeated resolution
does not overwrite it.

The oracle is now part of `ci/sql.sh adapter` and `ci/sql.sh oracle`. Turso
production code and its twelve-patch series are unchanged by this checkpoint.

## Qualification

All 57 durable KV tests passed in fresh processes under both the root workspace
and SQL workspace dependency lockfiles. All 32 bounded staged/retained/queued
model tests passed. Four selected Rocks API regressions passed for shared runtime
ownership, bounded lanes, retained-view migration protection and leader loss.

The adapter gate passed 31 native SQL tests, six differential cases, the pinned
SQLite oracles including the 29 new schedules, and strict SQL Clippy. The CLI
gate passed its error-mapping unit test, eight fault-enabled process cases and
seven normal production process cases, plus Clippy and its production dependency
audit. Strict shared-package Clippy, affected-file formatting and diff checks
also passed.

The bounded upper gate passed all 92 stages in 219.951 seconds under the unchanged
300-second limit. It includes 204 protocol scenarios, 48 workspace tests, 30
sharding tests and the proof and negative-control gates. Its 331 source inputs
matched after qualification, as did the separate 285-input frozen manifest.
The report is `mako-upper/upper/runs/20261129T153532-ia3x3bqn/report.json`, relative
to `/var/tmp/mako-turso-sql-build`.

The SQL adapter and CLI reports are under `runs/20261129T153953-nhWg9z` and
`runs/20261129T154727-fFbJpX` in that build directory. Raw logs, failed runs,
manifests and the upper report are hashed in
[successor-writers-logs.sha256](successor-writers-logs.sha256).
Mainline was fetched again and remains
`f5726dcfb5720d55e41345dfd86d84a00fbc9709`.

Commands ran inside the build container with Rust 1.97.1:

```sh
export CARGO_TARGET_DIR=/build/mako-target CARGO_BUILD_JOBS=8 SQL_BUILD_DIR=/build
cargo test --locked --manifest-path crates/Cargo.toml -p mako-kv --test staged
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml --package mako-kv --features rocksdb-engine,test-hooks --test read_histories
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml --package mako-rocksdb --features native-fixtures --test native --case bounded_lanes_recover_after_drop_and_invalid_requests --case shared_runtime::kv_and_rocks_share_conflicts_and_session_owned_runtime_lifetime --case shared_runtime::retained_kv_view_holds_migration_until_read_only_completion --case shared_runtime::retained_kv_view_refuses_to_follow_a_new_raft_leader
bash ci/sql.sh adapter
bash ci/sql.sh cli
BUILD_DIR=/build/mako-upper bash ci/upper.sh --cpus 8
cargo clippy --locked --manifest-path crates/Cargo.toml -p mako-kv -p mako-runtime -p mako-rocksdb -p mako-workloads --all-targets --features mako-runtime/replication,mako-runtime/rocksdb-engine,mako-workloads/native-storage,mako-workloads/logging,mako-rocksdb/native-fixtures,mako-kv/test-hooks --no-deps -- -D warnings
```

## Next work

Implement explicit transaction-mode reservations through the distributed
transaction service. BEGIN IMMEDIATE must refuse competing writer admission
before effects. Reservation ownership must survive prepare and recovery, and
must remain fenced after uncertain completion. EXCLUSIVE additionally needs a
defined interaction with readers and the supported journal-mode policy. The
default deferred path must retain the qualified Mako OCC concurrency contract.
