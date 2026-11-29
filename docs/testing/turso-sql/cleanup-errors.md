# Logical cleanup failures retain the original error

Four additional model histories check failures during SQL error handling.
The previous Turso step paths logged an abort failure and returned only the
original constraint or I/O error. This hid unresolved cleanup from the caller.
Returning only the cleanup error would also be wrong when it is Busy after a
lost commit reply, because that would discard the original attempt context.

The eighth patch adds `LimboError::LogicalCleanupFailure` with separate boxed
operation and cleanup errors. Its core SQLite result code is SQLITE_IOERR, 10.
Instruction errors, failed I/O completions and FAIL-mode completion use it
when a logical session's abort fails. Native storage keeps its existing error
precedence. Both errors remain available as structured values and in the
message; no operation is replayed to recover them.

Patch:
[`0008-preserve-logical-cleanup-failures-with-operation-errors.patch`](../../../dependencies/turso/0008-preserve-logical-cleanup-failures-with-operation-errors.patch).
Patched tree: `b9137fad68988d6882f0d58353d212c5a22b3a32`.
Patch SHA-256: `d086f77b1ba27c4fd30cb2cd58af36d543ab5922cffff143bad5df96266bf039`.
The Turso pin remains `a574b02af3fd637a620b62525c6b62250c887654`.

The tests cover:

- A multirow UNIQUE failure followed by failed rollback. The returned error
  retains both failures. The model refuses later access while cleanup is
  unresolved; successful cleanup leaves no partial rows.
- A pending INSERT completion that fails, followed by failed rollback. The
  returned error retains both the I/O failure and cleanup failure.
- A commit published in the model whose completion fails. Rollback refuses
  because the commit is pending. The returned error retains the original
  attempt context, and the committed row remains present exactly once.
- A trigger raises FAIL after inserting a row. FAIL keeps that row, but the
  ensuing commit loses its reply. The error retains the trigger failure and
  commit context; it does not discard the accepted insert.

The first three histories failed before the implementation. Their logs remain
available. These are controlled model failures, not distributed recovery
qualification. Native Mako transaction identities and resolution still need to
be connected through the SQL adapter. Other upstream error mappings and all
application bindings remain part of compatibility qualification.

## Qualification

The fixed eight-patch tree passed all 31 logical model tests and all 1,870 native
core tests, with the existing nine ignored core tests. The unchanged upstream
SQL selection passed 23,360 cases with 873 skips and no failures in 101.61 seconds.
Formatting and source verification passed. A fresh checkout in
`/build/turso-replay-2d-cleanup-error` reproduced the recorded tree.

Commands use `SQL_BUILD_DIR=/build CARGO_BUILD_JOBS=8 bash ci/sql.sh` with
`model`, `core` and `conformance`, in the Rust 1.97.1 build container.
Raw logs remain under `/var/tmp/mako-turso-sql-build`; relative paths and hashes
are in [cleanup-error-logs.sha256](cleanup-error-logs.sha256). The failing
before-run is retained. The unchanged SQLite oracles passed at the preceding
checkpoint; these backend failure injections have no direct SQLite counterpart.
Mako runtime/protocol code was unchanged and was not retested for this change.
The latest mainline fetch remained at
`f5726dcfb5720d55e41345dfd86d84a00fbc9709`.

## Next work

Implement and qualify native read ownership that survives writer completion.
The existing staged and queued Mako sessions consume their participant at
commit. SQLite requires the prior snapshot plus the writer's own committed
effects to remain available to open cursors. Native storage, bounded state,
route protection, lease renewal, failures and release must satisfy this before
Turso's retained-view contract can become an operational Mako SQL interface.

Explicit writer reservations, stale upgrades, active-write rollback and cursor
invalidation, remaining SQL error states and the real adapter remain open in
phase 2d. Phase 3's catalog and ordered record implementation also remains open.
