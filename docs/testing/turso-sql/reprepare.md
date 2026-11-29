# Reprepare within an existing logical view

An older prepared statement can encounter a schema mismatch after another
statement on the same connection has already started reading. Turso's generic
autocommit cleanup ended that shared logical view before recompiling the old
statement. The new statement then captured newer data, changing the snapshot
under the still-active reader.

The regression prepares SELECT, commits ALTER TABLE on another connection,
and starts a fresh SELECT on the first connection. After the second connection
updates value 20 to 21, the old prepared SELECT is stepped. SQLite reparses it
against the existing snapshot and returns 20. The previous logical path returned
21. The surviving original cursor must also keep 20; a new SELECT after both
cursors close must see 21.

The seventh patch skips autocommit transaction teardown when another logical
reader is active. Reprepare uses the schema from that view. The existing
statement reset and reader-count paths still control its eventual release.
Native pager and MVCC reprepare behavior is unchanged.

Patch:
[`0007-preserve-logical-snapshots-during-reprepare.patch`](../../../dependencies/turso/0007-preserve-logical-snapshots-during-reprepare.patch).
Patched tree: `4228e0a729c1b81d1e610b1148610dd24972ac5e`.
The upstream pin remains `a574b02af3fd637a620b62525c6b62250c887654`.
Patch SHA-256: `318bde8fca79228b11a59dd3a6dc8e0c5461cb938e0da4eb5db34ddc11197bf9`.

The SQLite builder now compiles the pinned engine once per invocation and
links the shell and all C oracles to that object. Every executable uses the
same compile-time features. The object is rebuilt unconditionally after source
verification, so this introduces no persistent object-cache acceptance rule.
The direct combined oracle run passed in 43 seconds. The new reprepare history
is the tenth transaction-state oracle case.

## Qualification

The fixed seven-patch tree passed all 27 logical model tests and all 1,870 native
core tests, with the existing nine ignored core tests. The unchanged upstream
SQL selection passed 23,360 cases with 873 skips and no failures. All combined
SQLite 3.50.4 oracles passed, including the ten transaction-state histories.
Formatting passed for both changed Turso files. A fresh checkout in
`/build/turso-replay-2d-reprepare` reproduced the recorded tree.

Commands use `SQL_BUILD_DIR=/build CARGO_BUILD_JOBS=8 bash ci/sql.sh` with
`model`, `core`, `conformance` and `oracle`, in the Rust 1.97.1 build container.
Raw logs remain under `/var/tmp/mako-turso-sql-build`; relative paths and hashes
are in [reprepare-logs.sha256](reprepare-logs.sha256). The failing before-run is
retained. Mako runtime/protocol code was unchanged and was not retested for this
frontend change. The latest mainline fetch remained at
`f5726dcfb5720d55e41345dfd86d84a00fbc9709`.

## Next work

Logical backend cleanup failures currently reach Program::abort, but several
upstream step paths only log those failures and return the original SQL error.
The caller needs both errors when cleanup is unresolved. Preserve the original
operation/outcome information instead of replacing it with a secondary Busy.
Explicit writer reservations, stale upgrades, active-write rollback and cursor
invalidation, native retained-view completion and full SQL outcome mapping
remain required for phase 2d.
